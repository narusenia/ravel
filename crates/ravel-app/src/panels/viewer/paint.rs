// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Canvas painting, toolbars, and overlay rendering for [`super::ViewerPanel`].

use std::sync::Arc;

use gpui::*;
use image::{Frame as ImageFrame, ImageBuffer, Rgba as ImageRgba};
use ravel_core::color::DisplayChannel;
use ravel_gpu::GpuFrameBuffer;
use ravel_i18n::t;
use ravel_ui::panels::viewer::{PixelReadoutFormat, ViewerResolution, display_channel_label_key};
use ravel_widgets::ActiveTokens as _;
use ravel_widgets::{Button, Icon, MenuButton as _, MenuItem};
use smallvec::SmallVec;

use super::interaction::comp_to_screen;
use super::overlay::{self, LabelPlacement, OverlayLabel, OverlayPainter, OverlayRegistry};
use super::state::{
    ViewerBackgroundMode, guide_hint, resolution_label, viewer_drag_cursor,
    viewer_pointer_hint_transition, zoom_factor,
};
use super::viewport;
use super::{KEY_CONTEXT, ViewerPanel, field, guides, overlay_colors};
use crate::assets::RavelIcon;
use crate::panels::media_bin::{DraggedAsset, add_assets_as_layers, dropped_asset_ids};
use crate::panels::{ToolState, ViewerReadoutFormat};
use crate::project_state::{ProjectState, ProjectStateHandle};

impl ViewerPanel {
    fn tool_toolbar(&self, cx: &mut Context<Self>) -> Div {
        let active = cx
            .try_global::<ToolState>()
            .map(|s| s.active)
            .unwrap_or_default();

        // Derived from the command table, not listed again: a tool with a
        // chord but no button is a shortcut nobody can discover, and a second
        // list is where that drift happens. The table's order is the strip's.
        let tools = ravel_ui::command::CommandId::all()
            .filter_map(ravel_ui::ToolKind::from_command)
            .collect::<Vec<_>>();

        let entity = cx.entity().downgrade();
        let mut row = div()
            .flex()
            .items_center()
            .gap_0p5()
            .px_1()
            .py_0p5()
            .border_b_1()
            .border_color(cx.tokens().colors.border);

        for tool in tools {
            let is_active = tool == active;
            let entity = entity.clone();
            let btn = Button::new(SharedString::from(tool.label_key()))
                .icon(Icon::new(RavelIcon::for_tool(tool)))
                .ghost()
                .compact()
                .selected(is_active)
                .tooltip(t!(tool.label_key()))
                .on_click(move |_, _window, cx| {
                    entity
                        .update(cx, |_this, cx| {
                            let mut state =
                                cx.try_global::<ToolState>().cloned().unwrap_or_default();
                            state.active = tool;
                            cx.set_global(state);
                            cx.notify();
                        })
                        .ok();
                });
            row = row.child(btn);
        }
        row
    }

    fn toolbar(&self, arrow_names: Vec<String>, cx: &mut Context<Self>) -> Div {
        let zoom_label = SharedString::from(format!("{:.0}%", self.zoom_percent()));
        let entity = cx.entity().downgrade();
        let background_entity = entity.clone();
        let resolution_entity = entity.clone();
        // Selected and effective are read together from one borrow: showing a
        // selection from before an adaptive downgrade next to the factor after
        // it would report a difference that never existed.
        let (selected_resolution, effective_resolution) = self
            .project(cx)
            .map(|project| {
                let project = project.read(cx);
                (
                    project.viewer_resolution(cx),
                    project.effective_viewer_resolution(cx),
                )
            })
            .unwrap_or_default();
        let background_mode = self.background_mode;
        let channel_entity = entity.clone();
        let display_channel = self
            .project(cx)
            .map(|project| project.read(cx).display_channel(cx))
            .unwrap_or_default();
        let readout_entity = entity.clone();
        let (pixel_readout, readout_format) = (
            self.project(cx)
                .is_some_and(|project| project.read(cx).pixel_readout(cx)),
            cx.try_global::<ViewerReadoutFormat>()
                .copied()
                .unwrap_or_default()
                .0,
        );
        let field_entity = entity.clone();
        let (field_display, field_map, field_opacity) =
            (self.field_display, self.field_map, self.field_opacity);
        let guide_entity = entity.clone();
        let (show_rulers, show_guides, guides_locked) =
            (self.show_rulers, self.show_guides, self.guides_locked);
        let attr_entity = entity.clone();
        let arrow_attr = self.geometry_arrow_attr.clone();
        let (show_indices, show_groups) = (self.show_geometry_indices, self.show_geometry_groups);
        div()
            .flex()
            .items_center()
            .flex_none()
            .gap_1()
            .px_1()
            .py(px(2.0))
            .border_t_1()
            .border_color(cx.tokens().colors.border)
            .child(
                Button::new("viewer-zoom-presets")
                    .compact()
                    .ghost()
                    .label(zoom_label)
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for percent in [25.0f32, 50.0, 100.0, 200.0, 400.0] {
                            let entity = entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(format!("{percent:.0}%")))
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                this.set_zoom_percent(percent);
                                                this.schedule_field_sample(cx);
                                                cx.notify();
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                Button::new("viewer-fit")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::ZoomFit))
                    .tooltip(t!("viewer.fit"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.zoom_to_fit();
                        this.schedule_field_sample(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("viewer-actual-size")
                    .compact()
                    .ghost()
                    .icon(Icon::new(RavelIcon::ZoomActualSize))
                    .tooltip(t!("viewer.actual_size"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.set_zoom_percent(100.0);
                        this.schedule_field_sample(cx);
                        cx.notify();
                    })),
            )
            .child(
                // Beside the zoom readout, not with the toggles on the right:
                // both are labelled scale readouts with a preset menu (display
                // scale and evaluation scale), while everything past the
                // spacer is an icon toggle for an overlay. `ui/viewer.md`
                // places the zoom controls in this toolbar and does not name a
                // slot for this one.
                Button::new("viewer-preview-resolution")
                    .compact()
                    .ghost()
                    .label(SharedString::from(resolution_label(
                        selected_resolution,
                        effective_resolution,
                    )))
                    .tooltip(t!("viewer.resolution"))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for factor in ViewerResolution::ALL {
                            let entity = resolution_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(factor.label_key())))
                                    // The tick follows the *selection*: it is
                                    // what the menu sets, and an adaptive
                                    // downgrade is not the user's choice.
                                    .checked(factor == selected_resolution)
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                this.set_preview_resolution(factor, cx);
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(div().flex_1())
            .child(
                Button::new("viewer-background-mode")
                    .compact()
                    .ghost()
                    .label(SharedString::from(t!(background_mode.label_key())))
                    .tooltip(t!("viewer.background_mode"))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for mode in ViewerBackgroundMode::ALL {
                            let entity = background_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(mode.label_key())))
                                    .checked(mode == background_mode)
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                this.set_background_mode(mode, cx);
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                // Beside the background mode, not with the icon toggles: both
                // are display options that change how the frame is shown
                // rather than something drawn over it, and both need a name
                // on screen because "which mode am I in" is the question the
                // channel views exist to answer.
                Button::new("viewer-display-channel")
                    .compact()
                    .ghost()
                    .label(SharedString::from(t!(display_channel_label_key(
                        display_channel
                    ))))
                    .tooltip(t!("viewer.channel"))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for channel in DisplayChannel::ALL {
                            let entity = channel_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(display_channel_label_key(
                                    channel
                                ))))
                                .checked(channel == display_channel)
                                .on_click(
                                    move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                this.set_display_channel(channel, cx);
                                            })
                                            .ok();
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
            .child(
                // Beside the channel picker: both answer "what am I being
                // shown", and the readout's own menu carries the only other
                // decision it has — which scale the numbers are on.
                Button::new("viewer-pixel-readout")
                    .compact()
                    .ghost()
                    .selected(pixel_readout)
                    .label(SharedString::from(t!("viewer.pixel_readout")))
                    .tooltip(t!("viewer.pixel_readout"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        let on = this
                            .project(cx)
                            .is_some_and(|project| project.read(cx).pixel_readout(cx));
                        this.set_pixel_readout(!on, cx);
                    }))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for format in PixelReadoutFormat::ALL {
                            let entity = readout_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(format.label_key())))
                                    .checked(format == readout_format)
                                    .on_click(move |_, _window, cx| {
                                        cx.set_global(ViewerReadoutFormat(format));
                                        entity.update(cx, |_this, cx| cx.notify()).ok();
                                    }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                Button::new("viewer-grid")
                    .compact()
                    .ghost()
                    .selected(self.show_grid)
                    .icon(Icon::new(RavelIcon::GridOverlay))
                    .tooltip(t!("viewer.grid"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.show_grid = !this.show_grid;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("viewer-safe-areas")
                    .compact()
                    .ghost()
                    .selected(self.show_safe_areas)
                    .icon(Icon::new(RavelIcon::SafeAreas))
                    .tooltip(t!("viewer.safe_areas"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.show_safe_areas = !this.show_safe_areas;
                        cx.notify();
                    })),
            )
            .child(
                // One menu rather than four buttons: rulers, guides, the lock
                // and "clear" all answer "what do I want the guides to do", and
                // only the first two are ever visible state.
                Button::new("viewer-rulers")
                    .compact()
                    .ghost()
                    .selected(self.show_rulers)
                    .icon(Icon::new(RavelIcon::Rulers))
                    .tooltip(t!("viewer.rulers"))
                    .dropdown_menu(move |menu, _window, _cx| {
                        let mut menu = menu;
                        for (key, checked, apply) in [
                            (
                                "viewer.rulers",
                                show_rulers,
                                (|this: &mut ViewerPanel| this.show_rulers = !this.show_rulers)
                                    as fn(&mut ViewerPanel),
                            ),
                            ("viewer.guides", show_guides, |this| {
                                this.show_guides = !this.show_guides
                            }),
                            ("viewer.guides_lock", guides_locked, |this| {
                                this.guides_locked = !this.guides_locked
                            }),
                        ] {
                            let entity = guide_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(key)))
                                    .checked(checked)
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                apply(this);
                                                cx.notify();
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        let entity = guide_entity.clone();
                        menu.separator().item(
                            MenuItem::new(SharedString::from(t!("viewer.guides_clear")))
                                // Clearing is a deletion, so the lock greys it
                                // out; `clear_guides` refuses it anyway.
                                .disabled(guides_locked)
                                .on_click(move |_, _window, cx| {
                                    entity.update(cx, |this, cx| this.clear_guides(cx)).ok();
                                }),
                        )
                    }),
            )
            .child(
                Button::new("viewer-geometry-bounds")
                    .compact()
                    .ghost()
                    .selected(self.show_geometry_bounds)
                    .icon(Icon::new(RavelIcon::GeometryBounds))
                    .tooltip(t!("viewer.geometry_bounds"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.show_geometry_bounds = !this.show_geometry_bounds;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("viewer-geometry-points")
                    .compact()
                    .ghost()
                    .selected(self.show_geometry_points)
                    .icon(Icon::new(RavelIcon::GeometryPoints))
                    .tooltip(t!("viewer.geometry_points"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.show_geometry_points = !this.show_geometry_points;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("viewer-geometry-paths")
                    .compact()
                    .ghost()
                    .selected(self.show_geometry_paths)
                    .icon(Icon::new(RavelIcon::GeometryPaths))
                    .tooltip(t!("viewer.geometry_paths"))
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        this.show_geometry_paths = !this.show_geometry_paths;
                        cx.notify();
                    })),
            )
            .child(
                // One menu for the three attribute visualisations, the way the
                // field menu holds its three: they answer "what about these
                // elements do I want to see", and the arrow picker is a list of
                // whatever the evaluated geometry actually carries rather than
                // a fixed set of reserved names.
                Button::new("viewer-geometry-attrs")
                    .compact()
                    .ghost()
                    .selected(
                        self.geometry_arrow_attr.is_some()
                            || self.show_geometry_indices
                            || self.show_geometry_groups,
                    )
                    .icon(Icon::new(RavelIcon::GeometryAttributes))
                    .tooltip(t!("viewer.geometry_attrs"))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        let selected = |name: Option<&str>| match (&arrow_attr, name) {
                            (Some(current), Some(name)) => current.as_ref() == name,
                            (None, None) => true,
                            _ => false,
                        };
                        for name in std::iter::once(None)
                            .chain(arrow_names.iter().map(|name| Some(name.as_str())))
                        {
                            let entity = attr_entity.clone();
                            let value: Option<SharedString> =
                                name.map(|name| SharedString::from(name.to_string()));
                            menu = menu.item(
                                MenuItem::new(SharedString::from(match name {
                                    Some(name) => {
                                        format!("{}: {name}", t!("viewer.geometry_arrows"))
                                    }
                                    None => t!("viewer.geometry_arrows_off").to_string(),
                                }))
                                .checked(selected(name))
                                .on_click(
                                    move |_, _window, cx| {
                                        let value = value.clone();
                                        entity
                                            .update(cx, |this, cx| {
                                                if this.geometry_arrow_attr != value {
                                                    this.geometry_arrow_attr = value;
                                                    cx.notify();
                                                }
                                            })
                                            .ok();
                                    },
                                ),
                            );
                        }
                        menu = menu.separator();
                        let entity = attr_entity.clone();
                        menu = menu.item(
                            MenuItem::new(SharedString::from(t!("viewer.geometry_indices")))
                                .checked(show_indices)
                                .on_click(move |_, _window, cx| {
                                    entity
                                        .update(cx, |this, cx| {
                                            this.show_geometry_indices =
                                                !this.show_geometry_indices;
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        );
                        let entity = attr_entity.clone();
                        menu.item(
                            MenuItem::new(SharedString::from(t!("viewer.geometry_groups")))
                                .checked(show_groups)
                                .on_click(move |_, _window, cx| {
                                    entity
                                        .update(cx, |this, cx| {
                                            this.show_geometry_groups = !this.show_geometry_groups;
                                            cx.notify();
                                        })
                                        .ok();
                                }),
                        )
                    }),
            )
            .child(
                // One menu rather than three controls: the display mode, the
                // colour map and the opacity are all "how do I want to look at
                // this field", and only the first of them is ever off.
                Button::new("viewer-field")
                    .compact()
                    .ghost()
                    .selected(field_display != field::FieldDisplay::Off)
                    .icon(Icon::new(RavelIcon::FieldOverlay))
                    .tooltip(t!("viewer.field"))
                    .dropdown_menu(move |mut menu, _window, _cx| {
                        for mode in field::FieldDisplay::ALL {
                            let entity = field_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(mode.label_key())))
                                    .checked(mode == field_display)
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                this.set_field_display(mode, cx);
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        menu = menu.separator();
                        for map in field::FieldColorMap::ALL {
                            let entity = field_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(t!(map.label_key())))
                                    .checked(map == field_map)
                                    .on_click(move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                if this.field_map != map {
                                                    this.field_map = map;
                                                    cx.notify();
                                                }
                                            })
                                            .ok();
                                    }),
                            );
                        }
                        menu = menu.separator();
                        for step in field::FIELD_OPACITY_STEPS {
                            let entity = field_entity.clone();
                            menu = menu.item(
                                MenuItem::new(SharedString::from(format!(
                                    "{}: {:.0}%",
                                    t!("viewer.field_opacity"),
                                    step * 100.0
                                )))
                                .checked((step - field_opacity).abs() < f32::EPSILON)
                                .on_click(
                                    move |_, _window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                if this.field_opacity != step {
                                                    this.field_opacity = step;
                                                    cx.notify();
                                                }
                                            })
                                            .ok();
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
    }

    pub(super) fn render_viewer(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let border_color = cx.tokens().colors.border;
        let bg = cx.tokens().colors.background;

        let viewport = self.viewport;
        let composition_resolution = self.composition_resolution;
        let image = self.image.clone();
        let gpu_frame = self.gpu_frame.clone();
        let viewport_origin = self.viewport_origin.clone();
        let viewport_size = self.viewport_size.clone();
        let background_mode = self.background_mode;
        let checkerboard_tile = self.checkerboard_tile.clone();
        let pointer_cursor = self.pointer_hint.cursor();
        // The rectangle the Zoom drag has swept so far, in panel-local pixels.
        // Without the band the gesture is invisible until the view jumps.
        let zoom_marquee = self.zoom_drag.and_then(|drag| drag.rect());
        let zoom_marquee_color = cx.tokens().colors.primary;
        let active_drag_cursor = viewer_drag_cursor(
            self.pan_drag.is_some(),
            self.move_drag.is_some(),
            self.shape_drag.is_some(),
            self.pen_session
                .as_ref()
                .is_some_and(|session| session.active_point.is_some()),
            self.handle_drag
                .as_ref()
                .and_then(|drag| drag.handle.id.path_handle_kind()),
            self.handle_drag
                .as_ref()
                .filter(|drag| drag.handle.id.shell().is_some())
                .map(|drag| drag.handle.hint)
                .or_else(|| self.guide_drag.as_ref().map(|drag| guide_hint(drag.axis))),
        );
        let composition_background = (|| {
            let project = cx.try_global::<ProjectStateHandle>()?.0.upgrade()?;
            let color = project.read(cx).active_composition(cx)?.background_color;
            Some(gpui::rgb_to_hsla(gpui::Rgba::new(
                color.r, color.g, color.b, color.a,
            )))
        })()
        .unwrap_or_else(gpui::black);

        // The ruler is the one mark that is not an overlay: it is pinned to the
        // panel's edges, which the composition rectangle leaves entirely as
        // soon as the view is zoomed in.
        let rulers = self.show_rulers.then(|| {
            (
                cx.tokens().colors.secondary,
                cx.tokens().colors.muted_foreground,
            )
        });
        // One snapshot feeds paint, labels, toolbar attribute list, and
        // hit-testing, so an overlay can never see a different world than the
        // pointer does.
        let overlay_context = self.overlay_context_cached(cx);
        let arrow_names = overlay::drawn_vector_attributes(&overlay_context);
        let overlays = OverlayRegistry::builtin();
        let labels = overlays.labels(&overlay_context);

        let field_display = self.field_display;
        let last_field_frame_size = self.last_field_frame_size.clone();
        let field_panel = cx.entity().downgrade();
        let content = div().relative().size_full().overflow_hidden().child(
            canvas(
                move |bounds: Bounds<Pixels>, _window, cx| {
                    let panel_size = (bounds.size.width.into(), bounds.size.height.into());
                    viewport_origin.set((bounds.origin.x.into(), bounds.origin.y.into()));
                    viewport_size.set(panel_size);
                    if field_display != field::FieldDisplay::Off
                        && let Some(resolution) = composition_resolution
                    {
                        let rect = viewport.rect(panel_size, resolution);
                        let frame_size = (rect.width, rect.height);
                        if last_field_frame_size.get() != frame_size {
                            last_field_frame_size.set(frame_size);
                            let field_panel = field_panel.clone();
                            cx.defer(move |cx| {
                                field_panel
                                    .update(cx, |this, cx| this.schedule_field_sample(cx))
                                    .ok();
                            });
                        }
                    }
                },
                move |bounds: Bounds<Pixels>, _, window, cx| {
                    let Some(resolution) = composition_resolution else {
                        return;
                    };
                    let panel_size = (bounds.size.width.into(), bounds.size.height.into());
                    let rect = viewport.rect(panel_size, resolution);
                    let frame_bounds = Bounds {
                        origin: point(bounds.origin.x + px(rect.x), bounds.origin.y + px(rect.y)),
                        size: size(px(rect.width), px(rect.height)),
                    };
                    match background_mode {
                        ViewerBackgroundMode::Composition => {
                            window.paint_quad(fill(frame_bounds, composition_background));
                        }
                        ViewerBackgroundMode::Checkerboard => {
                            if let Some(tile) = checkerboard_tile.as_ref() {
                                paint_checkerboard(window, frame_bounds, bounds, tile);
                            }
                        }
                        ViewerBackgroundMode::Solid => {
                            window.paint_quad(fill(frame_bounds, gpui::black()));
                        }
                    }
                    if let Some(image) = image.clone()
                        && let Err(err) = window.paint_image(
                            frame_bounds,
                            frame_bounds,
                            Corners::default(),
                            image,
                            0,
                            false,
                        )
                    {
                        tracing::error!(%err, "failed to paint viewer image");
                    }
                    // Ask the renderer that lent Ravel its device whether that
                    // device died — on **every** paint, not only when a GPU
                    // frame is in hand. A dead device stops producing frames,
                    // and the update that blanks the viewer takes the last one
                    // with it; hanging the announcement off a frame still being
                    // around is how a loss goes unreported for the rest of the
                    // session.
                    #[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
                    let host_device_loss = crate::workspace::host_device_loss_detected(window, cx);
                    // **macOS cannot ask.** `gpui_macos` is Metal-native and
                    // its `PlatformWindow` implements no `gpu_device_lost()` —
                    // the method exists only under
                    // `cfg(linux / freebsd / windows)` in the fork, so there is
                    // nothing to call, not merely an answer of `None`. A loss or a
                    // recreation on GPUI's own Metal renderer is therefore
                    // **not detected by Ravel** (`GPULOSS-4`); `false` here
                    // says "never observed", not "healthy". What Ravel does
                    // detect is the loss of the device it owns itself, above.
                    // Whether the fork should expose a native loss status is a
                    // separate question (`MED-APP-40`).
                    #[cfg(not(any(
                        target_os = "linux",
                        target_os = "freebsd",
                        target_os = "windows"
                    )))]
                    let host_device_loss = false;
                    let mut surface_lost = false;
                    let mut self_owned_device_loss = false;
                    if let Some(frame) = gpu_frame.as_ref() {
                        // Asked **before** the sample, not after: this frame's
                        // texture belongs to the device that produced it, and
                        // handing a renderer a texture from a dead device is
                        // undefined. The panel outlives the frame's device by
                        // exactly as long as it holds the frame, so "is that
                        // device still alive" is part of the capability
                        // question this guard answers (`GPULOSS-4`).
                        self_owned_device_loss = frame.device_state().lost();
                        if self_owned_device_loss {
                            tracing::warn!("viewer GPU device loss detected");
                        }
                        if self_owned_device_loss
                            || !paint_gpu_surface(frame, frame_bounds, window, cx)
                        {
                            // This window cannot sample the worker's texture — a
                            // second window on another device, or a device that
                            // changed under us. Painting nothing would leave the
                            // viewer blank for good, so turn the path off and ask
                            // for a CPU frame; the next update repaints normally.
                            surface_lost = true;
                            tracing::warn!(
                                "viewer GPU surface unavailable; falling back to the CPU frame"
                            );
                        }
                    }
                    // A self-owned context reports its loss through the shared
                    // state; the adopted host reports it through the renderer's
                    // own flag. Both observations leave the paint guard a pure
                    // capability check and reach the session through the
                    // existing deferred update — this unit announces the loss,
                    // it does not rebuild anything.
                    if (surface_lost || self_owned_device_loss || host_device_loss)
                        && let Some(project) = cx
                            .try_global::<ProjectStateHandle>()
                            .and_then(|handle| handle.0.upgrade())
                    {
                        cx.defer(move |cx| {
                            project.update(cx, |project, cx| {
                                // Capability first, announcement second. Turning
                                // the surface off is what asks for the CPU frame
                                // that replaces the one this paint refused, and
                                // the request it posts reports the loss on its
                                // way through — so the order that ends with a
                                // picture on screen is this one, not the reverse.
                                if surface_lost {
                                    project.configure_viewer_surface(false, cx);
                                }
                                project.report_gpu_device_loss(host_device_loss, cx);
                            });
                        });
                    }
                    let mut painter = OverlayPainter::new(frame_bounds, resolution);
                    overlays.paint(&overlay_context, &mut painter);
                    overlay::paint_primitives(&painter.finish(), window);
                    // Over the overlays: the strips are chrome the guides are
                    // dragged out of, and a mark that slid under the picture
                    // would be a target the pointer cannot reach.
                    if let Some((background, tick)) = rulers {
                        overlay::paint_primitives(
                            &guides::ruler_primitives(
                                bounds,
                                frame_bounds,
                                resolution,
                                background,
                                tick,
                            ),
                            window,
                        );
                    }
                    if let Some(marquee) = zoom_marquee {
                        window.paint_quad(
                            outline(
                                Bounds {
                                    origin: point(
                                        bounds.origin.x + px(marquee.x),
                                        bounds.origin.y + px(marquee.y),
                                    ),
                                    size: size(px(marquee.width), px(marquee.height)),
                                },
                                zoom_marquee_color,
                                BorderStyle::default(),
                            )
                            .border_widths(px(1.0)),
                        );
                    }
                    if let Some(cursor) = active_drag_cursor {
                        window.set_window_cursor_style(cursor);
                    }
                },
            )
            .size_full(),
        );

        // Composition-anchored labels go through the viewport the pointer is
        // resolved with, so an index label sits on the mark it names.
        let label_viewport = self.composition_resolution.map(|resolution| {
            (
                self.viewport.rect(self.viewport_size.get(), resolution),
                resolution,
            )
        });
        let content = if !labels.is_empty() {
            let mono = crate::fonts::mono_font(cx);
            content.children(
                labels
                    .into_iter()
                    .filter_map(|label| overlay_label_element(label, label_viewport, &mono)),
            )
        } else if self.composition_resolution.is_none() {
            content.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(cx.tokens().colors.muted_foreground)
                    .child(SharedString::from(t!("viewer.no_output"))),
            )
        } else {
            content
        };

        // The interaction surface is the canvas area only, so toolbar
        // clicks and wheel events never zoom or pan the composition.
        let drop_highlight = cx.tokens().colors.drop_target;
        let content = div()
            .id("viewer-canvas-area")
            .flex_1()
            .min_h_0()
            .cursor(pointer_cursor)
            // A MediaBin asset dropped on the picture becomes a layer at the
            // playhead: the Viewer shows one instant, so that instant is the
            // only frame a drop here can mean (unit 10).
            .drag_over::<DraggedAsset>(move |style, _drag, _window, _cx| style.bg(drop_highlight))
            .on_drop(cx.listener(|_this, drag: &DraggedAsset, _window, cx| {
                let assets = dropped_asset_ids(drag, cx);
                add_assets_as_layers(&assets, ProjectState::playhead_frame(cx), cx);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.pan_mouse_down(event, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    this.left_mouse_down(event, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Middle,
                cx.listener(|this, event: &MouseUpEvent, _window, cx| {
                    this.pan_ended(cx);
                    this.resolve_hover(event.position, cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _window, cx| {
                    this.pan_ended(cx);
                    this.zoom_ended(cx);
                    this.move_ended(cx);
                    this.box_select_ended(event.position, cx);
                    this.shape_ended(cx);
                    this.pen_point_ended(cx);
                    this.handle_drag_ended(cx);
                    this.guide_drag_ended(event.position, cx);
                    // Last, after every gesture has committed: the handles
                    // have moved with the drag, so what the pointer rests on
                    // now is not what it rested on at the press — and a hand
                    // that does not move afterwards sends nothing else that
                    // would notice.
                    this.resolve_hover(event.position, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                // Before the gesture match, not inside one of its arms: the
                // readout follows the pointer whatever the pointer is doing,
                // and several arms below return early.
                this.track_readout_pointer(event.position, cx);
                match event.pressed_button {
                    Some(MouseButton::Middle) => {
                        this.cancel_move(cx);
                        this.cancel_box_select(cx);
                        this.cancel_shape(cx);
                        this.cancel_handle_drag(cx);
                        this.cancel_guide_drag(cx);
                        this.pan_dragged(event.position, cx);
                    }
                    Some(MouseButton::Left) => this.left_dragged(event, cx),
                    _ => {
                        // Repaint on the way out: the Zoom marquee is painted
                        // from `zoom_drag`, and the hint block below returns
                        // early whenever the pointer is off the composition or
                        // the hint is unchanged. A release the window never
                        // saw would otherwise leave the rectangle on screen
                        // until something else repainted the panel. Both are
                        // taken before the `||` so neither short-circuits.
                        let had_pan = this.pan_drag.take().is_some();
                        let had_zoom = this.zoom_drag.take().is_some();
                        if had_pan || had_zoom {
                            cx.notify();
                        }
                        this.pen_point_ended(cx);
                        this.cancel_move(cx);
                        this.cancel_box_select(cx);
                        this.cancel_shape(cx);
                        this.cancel_handle_drag(cx);
                        this.cancel_guide_drag(cx);
                        let state = this.pointer_state_at(event.position, cx);
                        // Cleared when the pointer leaves the composition
                        // too: a label left standing would name a grip
                        // nothing points at any more.
                        this.set_hovered_handle(state.and_then(|(_, handle)| handle), cx);
                        let Some((next, _)) = state else {
                            return;
                        };
                        if let Some(next) = viewer_pointer_hint_transition(
                            this.pointer_hint,
                            next,
                            this.pan_drag.is_some()
                                || this.move_drag.is_some()
                                || this.shape_drag.is_some()
                                || this.handle_drag.is_some(),
                        ) {
                            this.pointer_hint = next;
                            cx.notify();
                        }
                    }
                }
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _window, cx| {
                let Some(resolution) = this.composition_resolution else {
                    return;
                };
                let delta = event.delta.pixel_delta(px(20.0));
                let dy: f32 = delta.y.into();
                if dy == 0.0 {
                    return;
                }
                let current = this.viewport.zoom(this.viewport_size.get(), resolution);
                let requested = current * zoom_factor(dy);
                this.viewport.zoom_toward(
                    requested,
                    this.local_position(event.position),
                    this.viewport_size.get(),
                    resolution,
                );
                this.schedule_field_sample(cx);
                cx.notify();
            }))
            .child(content);

        div()
            .id("viewer-panel")
            .size_full()
            .flex()
            .flex_col()
            .bg(bg)
            .border_t_1()
            .border_color(border_color)
            .track_focus(&self.focus_handle)
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.key.as_str() == "escape" && this.move_drag.is_some() {
                    this.cancel_move(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.shape_drag.is_some() {
                    this.cancel_shape(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.handle_drag.is_some() {
                    this.cancel_handle_drag(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.guide_drag.is_some() {
                    this.cancel_guide_drag(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.box_select.is_some() {
                    this.cancel_box_select(cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.zoom_drag.is_some() {
                    this.zoom_drag = None;
                    cx.notify();
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "escape" && this.pen_session.is_some() {
                    this.finalize_pen_session(false, cx);
                    cx.stop_propagation();
                } else if event.keystroke.key.as_str() == "h" && !event.is_held {
                    let mut state = cx.try_global::<ToolState>().cloned().unwrap_or_default();
                    if !state.hand_hold {
                        state.previous = state.active;
                        state.active = ravel_ui::ToolKind::Hand;
                        state.hand_hold = true;
                        cx.set_global(state);
                        cx.notify();
                    }
                }
            }))
            .on_key_up(cx.listener(|_this, event: &KeyUpEvent, _window, cx| {
                if event.keystroke.key.as_str() == "h" {
                    let mut state = cx.try_global::<ToolState>().cloned().unwrap_or_default();
                    if state.hand_hold {
                        state.active = state.previous;
                        state.hand_hold = false;
                        cx.set_global(state);
                        cx.notify();
                    }
                }
            }))
            .child(self.tool_toolbar(cx))
            .child(content)
            .child(self.toolbar(arrow_names, cx))
    }
}

/// Render a screen-space overlay label as an element. GPUI shapes text
/// through elements, so labels take this path instead of the canvas painter.
///
/// `viewport` is the composition rectangle and resolution a composition-anchored
/// label is placed through — the same pair the pointer is resolved with. `None`
/// when there is no composition on screen, and such a label then has nowhere to
/// sit and is dropped.
///
/// `mono` is the monospace family every label but the centered one is set in.
/// Passed rather than read here because this is not a `Render` method and the
/// family is the theme's ([`crate::fonts::mono_font`], so the Japanese
/// fallback comes with it — the status line is translated).
pub(super) fn overlay_label_element(
    label: OverlayLabel,
    viewport: Option<(viewport::Rect, (u32, u32))>,
    mono: &Font,
) -> Option<Div> {
    let text = div().text_xs().text_color(label.color);
    // Every label but one is a readout whose digits change under the pointer
    // or the playhead, and proportional digits make the corner jitter while
    // they do — the same reason the Timeline's ruler labels are monospaced.
    // The centered label is the evaluation error, which is a sentence.
    let text = if matches!(label.placement, LabelPlacement::CanvasCenter) {
        text
    } else {
        text.font(mono.clone())
    };
    let text = text.child(label.text.clone());
    Some(match label.placement {
        LabelPlacement::CanvasCenter => div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(text),
        LabelPlacement::CanvasTopLeft => div().absolute().top_2().left_2().child(text),
        LabelPlacement::CanvasBottomLeft => div().absolute().bottom_2().left_2().child(text),
        LabelPlacement::CanvasTopRight => div().absolute().top_2().right_2().child(text),
        LabelPlacement::Comp(comp) => {
            let (rect, resolution) = viewport?;
            let (x, y) = comp_to_screen(comp, rect, resolution.0);
            div().absolute().left(px(x)).top(px(y)).child(text)
        }
    })
}

/// Overlay line color: light gray that stays readable over both the black
/// frame and bright content.
pub(super) fn overlay_line_color() -> Hsla {
    overlay_colors::SAFE_AREA_LINE_COLOR
}

pub(super) const CHECKER_CELL_PX: f32 = 12.0;

/// Number of checkerboard cells per tile edge. Must be even so adjacent tiles
/// preserve the alternating light/dark parity across tile boundaries.
pub(super) const CHECKER_TILE_CELLS: usize = 24;

/// Screen-space side length of one pre-rasterized checkerboard tile
/// (`24 × 12 = 288 px`). Covers a 1080p frame in 28 textured quads instead of
/// 14,400 per-cell quads while keeping every cell fixed at 12 screen pixels.
pub(super) const CHECKER_TILE_PX: f32 = CHECKER_CELL_PX * CHECKER_TILE_CELLS as f32;

fn hsla_to_bgra(color: Hsla) -> [u8; 4] {
    let linear = crate::panels::shared::linear_rgba_from_hsla(color);
    let [r, g, b, a] = ravel_core::color::to_display_rgba8(linear);
    [b, g, r, a]
}

/// Build the raw straight-alpha BGRA pixels for one
/// `CHECKER_TILE_PX × CHECKER_TILE_PX` checkerboard tile.
pub(super) fn build_checkerboard_tile_pixels() -> (u32, Vec<u8>) {
    let cell = CHECKER_CELL_PX as usize;
    let side = cell * CHECKER_TILE_CELLS;
    let colors = [
        hsla_to_bgra(overlay_colors::CHECKER_CELLS[0]),
        hsla_to_bgra(overlay_colors::CHECKER_CELLS[1]),
    ];
    let mut bytes = vec![0u8; side * side * 4];
    for y in 0..side {
        let cell_row = y / cell;
        let row_offset = y * side * 4;
        for x in 0..side {
            let cell_col = x / cell;
            let light = (cell_row + cell_col).is_multiple_of(2);
            let px_offset = row_offset + x * 4;
            bytes[px_offset..px_offset + 4].copy_from_slice(&colors[usize::from(light)]);
        }
    }
    (side as u32, bytes)
}

/// Rasterize one repeatable checkerboard tile into a GPUI [`RenderImage`].
pub(super) fn build_checkerboard_tile() -> Option<Arc<RenderImage>> {
    let (side, bytes) = build_checkerboard_tile_pixels();
    let buffer = ImageBuffer::<ImageRgba<u8>, _>::from_raw(side, side, bytes)?;
    Some(Arc::new(RenderImage::new(SmallVec::from_elem(
        ImageFrame::new(buffer),
        1,
    ))))
}

/// Compute the visible `CHECKER_TILE_PX × CHECKER_TILE_PX` tile positions
/// needed to cover the visible portion of a `(width, height)` frame.
pub(super) fn checkerboard_tiles(
    width: f32,
    height: f32,
    visible: (f32, f32, f32, f32),
) -> Vec<(f32, f32, f32, f32)> {
    let left = visible.0.clamp(0.0, width);
    let top = visible.1.clamp(0.0, height);
    let right = visible.2.clamp(left, width);
    let bottom = visible.3.clamp(top, height);
    if right <= left || bottom <= top {
        return Vec::new();
    }
    let first_column = (left / CHECKER_TILE_PX).floor() as usize;
    let first_row = (top / CHECKER_TILE_PX).floor() as usize;
    let end_column = (right / CHECKER_TILE_PX).ceil() as usize;
    let end_row = (bottom / CHECKER_TILE_PX).ceil() as usize;
    let mut tiles = Vec::with_capacity(
        end_column
            .saturating_sub(first_column)
            .saturating_mul(end_row.saturating_sub(first_row)),
    );
    for row in first_row..end_row {
        for column in first_column..end_column {
            let x = column as f32 * CHECKER_TILE_PX;
            let y = row as f32 * CHECKER_TILE_PX;
            tiles.push((x, y, CHECKER_TILE_PX, CHECKER_TILE_PX));
        }
    }
    tiles
}

pub(super) fn paint_checkerboard(
    window: &mut Window,
    frame: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    tile: &Arc<RenderImage>,
) {
    let clip_frame = frame.intersect(&clip);
    if clip_frame.size.width <= Pixels::ZERO || clip_frame.size.height <= Pixels::ZERO {
        return;
    }
    let width: f32 = frame.size.width.into();
    let height: f32 = frame.size.height.into();
    let frame_x: f32 = frame.origin.x.into();
    let frame_y: f32 = frame.origin.y.into();
    let clip_x: f32 = clip.origin.x.into();
    let clip_y: f32 = clip.origin.y.into();
    let clip_width: f32 = clip.size.width.into();
    let clip_height: f32 = clip.size.height.into();
    let visible = (
        clip_x - frame_x,
        clip_y - frame_y,
        clip_x + clip_width - frame_x,
        clip_y + clip_height - frame_y,
    );
    window.with_content_mask(Some(ContentMask { bounds: clip_frame }), |window| {
        for (x, y, tile_w, tile_h) in checkerboard_tiles(width, height, visible) {
            let tile_bounds = Bounds {
                origin: point(frame.origin.x + px(x), frame.origin.y + px(y)),
                size: size(px(tile_w), px(tile_h)),
            };
            if let Err(err) = window.paint_image(
                tile_bounds,
                tile_bounds,
                Corners::default(),
                Arc::clone(tile),
                0,
                false,
            ) {
                tracing::error!(%err, "failed to paint checkerboard tile");
            }
        }
    });
}

/// Paint a worker-owned display texture through the fork's generic surface
/// path. The texture pointer is borrowed only for this call; `gpu_frame` stays
/// in the panel until the scene has consumed it.
#[cfg(target_os = "macos")]
pub(super) fn paint_gpu_surface(
    frame: &GpuFrameBuffer,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    _cx: &gpui::App,
) -> bool {
    let Some(handles) = window.native_gpu_handles() else {
        return false;
    };
    // GPUI owns this callback through the Metal command buffer, so the pooled
    // texture cannot return to Ravel's pool until the surface has finished
    // sampling it.
    let completion = frame.completion_signal();
    ravel_gpu::interop::with_surface_texture(frame, handles.device(), |texture, width, height| {
        window.paint_surface(
            bounds,
            gpui::SurfaceSource::Texture {
                texture,
                size: size(
                    DevicePixels::from(width as i32),
                    DevicePixels::from(height as i32),
                ),
                completion: Some(completion),
            },
        );
    })
    .is_some()
}

/// The wgpu-backed platforms need no interop at all: GPUI's renderer runs on
/// the device Ravel was handed at startup, so the frame's own texture is
/// already the host's. The completion callback is retained by GPUI's wgpu
/// submission until the renderer has finished sampling the texture, keeping
/// the pooled frame lease alive across the surface draw.
///
/// **The release is late, never early.** GPUI hands the callback to
/// `wgpu::Queue::on_submitted_work_done`, and wgpu only runs such callbacks
/// during a later `submit` / `poll` — which for GPUI means the next frame it
/// draws. So a frame's lease returns to the pool one draw after the GPU
/// actually finished with it. That errs on the safe side of the race `ZC-4`
/// closed, and it cannot stall evaluation: `TexturePool::acquire` allocates
/// when nothing idle matches rather than waiting. The cost is at most one
/// extra pooled texture held while the window sits idle.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "windows"))]
pub(super) fn paint_gpu_surface(
    frame: &GpuFrameBuffer,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &gpui::App,
) -> bool {
    // A lost device recovers on a later draw; sampling its textures meanwhile
    // is not safe, so this frame falls back instead. `None` means the backend
    // cannot say, which is not the same as "healthy" — treat the unknown as
    // lost and take the CPU road, the way the capability check does.
    if window.gpu_device_lost().unwrap_or(true) {
        return false;
    }
    // **The flag alone is not enough.** Recovery gives the renderer a brand new
    // device and clears the flag, and this frame's texture still belongs to the
    // dead one. Ask whether the renderer is on the device Ravel adopted rather
    // than whether it is unhappy right now.
    if !crate::workspace::host_device_unchanged(window, cx) {
        return false;
    }
    let texture = ravel_gpu::interop::surface_texture_wgpu(frame);
    let size = size(
        DevicePixels::from(frame.width() as i32),
        DevicePixels::from(frame.height() as i32),
    );
    window.paint_surface(bounds, texture, size, Some(frame.completion_signal()));
    true
}

/// Targets without a wgpu-backed GPUI renderer keep the CPU road.
///
/// Ravel enables GPUI's `wgpu` renderer on Windows, so Windows uses the
/// wgpu-backed implementation above and shares the adopted DX12 device. The
/// remaining targets have no compatible surface API and must fall back.
#[cfg(not(any(
    target_os = "macos",
    target_os = "linux",
    target_os = "freebsd",
    target_os = "windows"
)))]
pub(super) fn paint_gpu_surface(
    _frame: &GpuFrameBuffer,
    _bounds: Bounds<Pixels>,
    _window: &mut Window,
    _cx: &gpui::App,
) -> bool {
    false
}
