// Copyright 2026 Ravel Contributors
// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Every way `ravel-cli` can refuse or fail, and the exit code each one
//! reports.
//!
//! # Two texts, on purpose
//!
//! [`CliError`] carries a `thiserror` `Display` that is the **diagnostic**:
//! English, unlocalized, and what goes into the log and into the `detail`
//! field of the machine-readable output. [`CliError::localized`] is the
//! **user's** sentence, assembled from the locale catalogs, and is what
//! reaches the terminal. Keeping them apart is what lets a script grep a
//! stable string while a reader gets their own language.
//!
//! # Exit codes
//!
//! The codes are a contract with whatever drives the CLI, so they are
//! constants with names rather than integers spelled at the throw site. `2`
//! is `clap`'s own code for a bad command line and is left alone; everything
//! else is Ravel's.

use std::path::PathBuf;

use ravel_core::exposed::ExposedType;
use ravel_core::exposed::apply::ExposedApplyError;
use ravel_core::media::MediaError;
use ravel_core::media::encode::UnavailableReason;
use ravel_core::runtime::RenderError;
use ravel_i18n::t;
use thiserror::Error;

/// Success.
pub const EXIT_OK: u8 = 0;
/// Something the CLI cannot classify: a worker that vanished, a poisoned
/// lock. Always a bug rather than a user mistake.
pub const EXIT_INTERNAL: u8 = 1;
/// The command line itself is wrong. `clap`'s own code for a parse failure,
/// reused for arguments that only the document can invalidate (an unknown
/// composition, a range that covers nothing).
pub const EXIT_USAGE: u8 = 2;
/// The project could not be read.
pub const EXIT_LOAD: u8 = 3;
/// A `--param` names something undeclared, or its value does not fit the
/// declared type.
pub const EXIT_PARAM: u8 = 4;
/// The requested output format cannot be written here.
pub const EXIT_CODEC: u8 = 5;
/// Output files already exist and `--overwrite` was not given.
pub const EXIT_OUTPUT_EXISTS: u8 = 6;
/// Compiling or evaluating the composition failed.
pub const EXIT_EVAL: u8 = 7;
/// The encoder refused a frame or could not close its output.
pub const EXIT_ENCODE: u8 = 8;
/// The render was interrupted. Not `130`: Windows has no `128 + signal`
/// convention, and this code has to mean the same thing on every platform.
pub const EXIT_CANCELLED: u8 = 9;

/// Why the CLI stopped.
#[derive(Debug, Error)]
pub enum CliError {
    #[error("cannot read the project {path}: {detail}")]
    Load { path: PathBuf, detail: String },

    #[error("--param must be written NAME=VALUE, not {raw:?}")]
    ParamSyntax { raw: String },

    #[error("--param {name:?} takes {declared}, and {raw:?} is not one")]
    ParamValue {
        name: String,
        declared: ExposedType,
        raw: String,
    },

    /// `apply`'s own refusal, carried whole.
    ///
    /// Kept defensively rather than narrowed to the variants a command line
    /// can actually produce. `ExposedApplyError::TypeMismatch` is unreachable
    /// from here — the CLI parses each value *against its declared type*, so
    /// a mismatch is refused earlier as [`Self::ParamValue`] (`params.rs`
    /// spells the reasoning out) — but `apply` is `ravel-core`'s contract and
    /// gains variants on its own schedule. Enumerating the reachable subset
    /// here would turn every such addition into a silent misclassification;
    /// forwarding the error keeps one exit code (`EXIT_PARAM`) and one
    /// sentence covering whatever `apply` decides to refuse.
    #[error("the supplied parameters were refused: {0}")]
    ParamRejected(#[from] ExposedApplyError),

    #[error("the project has no composition called {0:?}")]
    UnknownComposition(String),

    #[error("the project has {} compositions called {name:?}: {ids:?}", ids.len())]
    AmbiguousComposition { name: String, ids: Vec<u64> },

    #[error("the project has no composition to render")]
    NoComposition,

    #[error("--range must be written START-END or START, not {raw:?}")]
    BadRange { raw: String },

    #[error("frame range {start}-{end} covers no frames")]
    EmptyRange { start: u64, end: u64 },

    #[error("the output file name is not usable: {0}")]
    OutputName(#[from] MediaError),

    #[error("{format} cannot be written in this build on this machine")]
    CodecUnavailable {
        format: &'static str,
        reason: UnavailableReason,
    },

    #[error("{format} is available here but Ravel has no writer for it yet")]
    CodecNoWriter { format: &'static str },

    #[error("{total} output file(s) already exist, starting with {first}")]
    OutputExists {
        first: PathBuf,
        total: usize,
        /// Up to [`ravel_core::runtime::render::CONFLICT_SAMPLE`] of the
        /// conflicting paths, for the machine-readable output.
        sample: Vec<PathBuf>,
    },

    #[error("rendering failed: {0}")]
    Eval(String),

    #[error("writing the output failed: {0}")]
    Encode(String),

    #[error("the render was interrupted")]
    Cancelled,

    /// `ravel-cli interactive` where nobody can answer.
    ///
    /// A usage failure rather than an internal one: the command is fine, the
    /// environment is not the one it is for. Refusing is the whole point —
    /// a prompt written into a pipe blocks forever on an answer that is
    /// never coming, and the script that started it hangs instead of failing.
    #[error("the interactive mode needs a terminal on standard input")]
    NotInteractive,

    /// `ravel-cli mcp`: the output directory is not under any `--allow-dir`.
    #[error("the output directory {path} is not under an allowed directory")]
    OutputNotAllowed { path: PathBuf },

    /// `ravel-cli mcp`, assembling a new project in memory.
    #[error("there is no draft project; call new_project first")]
    NoDraft,

    #[error("a draft project that was not saved is open; pass discard to replace it")]
    DraftExists,

    #[error("the edit failed at operation {index}: {source}")]
    Edit {
        index: usize,
        #[source]
        source: ravel_core::edit::EditError,
    },

    /// `ravel-cli mcp --attach`: nothing is listening on the live-edit door.
    #[error("no running Ravel app is listening for live edits")]
    AppNotRunning,

    /// The connection ended after the request was sent and before the answer.
    #[error("the Ravel app closed the connection before it answered")]
    AppDisconnected,

    /// The app answered with a failure; `code` is its own stable code.
    #[error("the app refused the edit ({code}): {message}")]
    LiveEdit {
        code: String,
        index: Option<usize>,
        message: String,
    },

    #[error("unknown node type {0:?}")]
    UnknownNodeType(String),

    /// A project is only ever saved to a path that does not exist yet.
    #[error("{path} already exists; a draft is only saved to a new file")]
    ProjectExists { path: PathBuf },

    #[error("{path} is not a .ravprj path")]
    BadProjectPath { path: PathBuf },

    #[error("saving {path} failed: {detail}")]
    SaveFailed { path: PathBuf, detail: String },

    #[error("no usable GPU adapter: {0}")]
    Gpu(String),

    #[error("the interrupt handler could not be installed: {0}")]
    InterruptHandler(String),

    #[error("internal failure: {0}")]
    Internal(String),
}

impl CliError {
    /// The process exit code this failure reports.
    pub fn code(&self) -> u8 {
        match self {
            Self::Load { .. } => EXIT_LOAD,
            Self::ParamSyntax { .. } | Self::ParamValue { .. } | Self::ParamRejected(_) => {
                EXIT_PARAM
            }
            Self::UnknownComposition(_)
            | Self::AmbiguousComposition { .. }
            | Self::NoComposition
            | Self::BadRange { .. }
            | Self::EmptyRange { .. }
            | Self::OutputName(_)
            | Self::NotInteractive
            | Self::OutputNotAllowed { .. }
            | Self::NoDraft
            | Self::DraftExists
            | Self::Edit { .. }
            | Self::AppNotRunning
            | Self::AppDisconnected
            | Self::LiveEdit { .. }
            | Self::UnknownNodeType(_)
            | Self::BadProjectPath { .. } => EXIT_USAGE,
            Self::ProjectExists { .. } => EXIT_OUTPUT_EXISTS,
            Self::SaveFailed { .. } => EXIT_ENCODE,
            Self::CodecUnavailable { .. } | Self::CodecNoWriter { .. } => EXIT_CODEC,
            Self::OutputExists { .. } => EXIT_OUTPUT_EXISTS,
            Self::Eval(_) => EXIT_EVAL,
            Self::Encode(_) => EXIT_ENCODE,
            Self::Cancelled => EXIT_CANCELLED,
            Self::Gpu(_) | Self::InterruptHandler(_) | Self::Internal(_) => EXIT_INTERNAL,
        }
    }

    /// A stable identifier for the machine-readable output, so a caller can
    /// branch on the failure without matching a localized sentence or an
    /// exit code that groups several causes.
    pub fn id(&self) -> &'static str {
        match self {
            Self::Load { .. } => "load-failed",
            Self::ParamSyntax { .. } => "param-syntax",
            Self::ParamValue { .. } => "param-type",
            Self::ParamRejected(_) => "param-rejected",
            Self::UnknownComposition(_) => "unknown-composition",
            Self::AmbiguousComposition { .. } => "ambiguous-composition",
            Self::NoComposition => "no-composition",
            Self::BadRange { .. } => "bad-range",
            Self::EmptyRange { .. } => "empty-range",
            Self::OutputName(_) => "bad-output-name",
            Self::CodecUnavailable { .. } => "codec-unavailable",
            Self::CodecNoWriter { .. } => "codec-no-writer",
            Self::OutputExists { .. } => "output-exists",
            Self::Eval(_) => "eval-failed",
            Self::Encode(_) => "encode-failed",
            Self::Cancelled => "cancelled",
            Self::NotInteractive => "not-interactive",
            Self::OutputNotAllowed { .. } => "output-not-allowed",
            Self::NoDraft => "no-draft",
            Self::DraftExists => "draft-exists",
            Self::Edit { source, .. } => source.code(),
            Self::AppNotRunning => "app-not-running",
            Self::AppDisconnected => "app-disconnected",
            Self::LiveEdit { .. } => "live-edit-refused",
            Self::UnknownNodeType(_) => "unknown-node-type",
            Self::ProjectExists { .. } => "project-exists",
            Self::BadProjectPath { .. } => "bad-project-path",
            Self::SaveFailed { .. } => "save-failed",
            Self::Gpu(_) => "no-gpu",
            Self::InterruptHandler(_) => "interrupt-handler",
            Self::Internal(_) => "internal",
        }
    }

    /// The sentence a person reads, in the active locale.
    pub fn localized(&self) -> String {
        match self {
            Self::Load { path, detail } => t!("cli.error.load")
                .replace("{path}", &path.display().to_string())
                .replace("{detail}", detail),
            Self::ParamSyntax { raw } => t!("cli.error.param_syntax").replace("{raw}", raw),
            Self::ParamValue {
                name,
                declared,
                raw,
            } => t!("cli.error.param_value")
                .replace("{name}", name)
                .replace("{type}", &declared.to_string())
                .replace("{raw}", raw),
            Self::ParamRejected(error) => {
                t!("cli.error.param_rejected").replace("{detail}", &error.to_string())
            }
            Self::UnknownComposition(name) => {
                t!("cli.error.unknown_composition").replace("{name}", name)
            }
            Self::AmbiguousComposition { name, ids } => {
                let ids = ids
                    .iter()
                    .map(u64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                // The ids go in the sentence so the next command can be typed
                // straight from it: `--comp <id>` is the way out.
                t!("cli.error.ambiguous_composition")
                    .replace("{name}", name)
                    .replace("{ids}", &ids)
            }
            Self::NoComposition => t!("cli.error.no_composition"),
            Self::BadRange { raw } => t!("cli.error.bad_range").replace("{raw}", raw),
            Self::EmptyRange { start, end } => t!("cli.error.empty_range")
                .replace("{start}", &start.to_string())
                .replace("{end}", &end.to_string()),
            Self::OutputName(error) => {
                t!("cli.error.output_name").replace("{detail}", &error.to_string())
            }
            Self::CodecUnavailable { format, reason } => t!("cli.error.codec_unavailable")
                .replace("{format}", format)
                .replace("{reason}", &localized_reason(reason)),
            Self::CodecNoWriter { format } => {
                t!("cli.error.codec_no_writer").replace("{format}", format)
            }
            Self::OutputExists { first, total, .. } => {
                ravel_i18n::translate_count("cli.error.output_exists", *total as u64)
                    .replace("{first}", &first.display().to_string())
            }
            Self::Eval(detail) => t!("cli.error.eval").replace("{detail}", detail),
            Self::Encode(detail) => t!("cli.error.encode").replace("{detail}", detail),
            Self::Cancelled => t!("cli.error.cancelled"),
            Self::NotInteractive => t!("cli.error.not_interactive"),
            Self::OutputNotAllowed { path } => {
                t!("cli.error.output_not_allowed").replace("{path}", &path.display().to_string())
            }
            Self::NoDraft => t!("cli.error.no_draft"),
            Self::DraftExists => t!("cli.error.draft_exists"),
            // The operation's own text is the diagnostic; a locale key cannot
            // carry what it quotes.
            Self::Edit { index, source } => t!("cli.error.edit")
                .replace("{index}", &index.to_string())
                .replace("{detail}", &source.to_string()),
            Self::AppNotRunning => t!("cli.error.app_not_running"),
            Self::AppDisconnected => t!("cli.error.app_disconnected"),
            // The app's sentence is the diagnostic, as with `Edit`.
            Self::LiveEdit { code, message, .. } => t!("cli.error.live_edit")
                .replace("{code}", code)
                .replace("{message}", message),
            Self::UnknownNodeType(key) => t!("cli.error.unknown_node_type").replace("{key}", key),
            Self::ProjectExists { path } => {
                t!("cli.error.project_exists").replace("{path}", &path.display().to_string())
            }
            Self::BadProjectPath { path } => {
                t!("cli.error.bad_project_path").replace("{path}", &path.display().to_string())
            }
            Self::SaveFailed { path, detail } => t!("cli.error.save_failed")
                .replace("{path}", &path.display().to_string())
                .replace("{detail}", detail),
            Self::Gpu(detail) => t!("cli.error.gpu").replace("{detail}", detail),
            Self::InterruptHandler(detail) => {
                t!("cli.error.interrupt_handler").replace("{detail}", detail)
            }
            Self::Internal(detail) => t!("cli.error.internal").replace("{detail}", detail),
        }
    }
}

/// Turn a structured [`UnavailableReason`] into the phrase that completes
/// `cli.error.codec_unavailable`.
///
/// `ravel-core` deliberately keeps the reasons free of prose
/// (`media::encode`), so this is the one place the CLI puts words on them.
pub fn localized_reason(reason: &UnavailableReason) -> String {
    match reason {
        UnavailableReason::FfmpegNotLinked => t!("cli.codec.reason.ffmpeg_not_linked"),
        UnavailableReason::FfmpegEncoderMissing { candidates } => {
            t!("cli.codec.reason.ffmpeg_encoder_missing")
                .replace("{candidates}", &candidates.join(", "))
        }
        UnavailableReason::PlatformApiUnavailable { api } => {
            t!("cli.codec.reason.platform_api_unavailable").replace("{api}", api.id())
        }
        UnavailableReason::NoPlatformRouteOnThisOs => t!("cli.codec.reason.no_platform_route"),
        UnavailableReason::NotOffered => t!("cli.codec.reason.not_offered"),
    }
}

/// Classify a worker failure. The queue reports one error type for causes the
/// CLI has to keep apart — an existing output is the user's to resolve, an
/// evaluation failure is the project's, an encoder failure is the machine's.
impl From<RenderError> for CliError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::OutputExists { sample, total } => CliError::OutputExists {
                first: sample.first().cloned().unwrap_or_default(),
                total,
                sample,
            },
            RenderError::CompositionNotFound(comp) => {
                CliError::UnknownComposition(comp.raw().to_string())
            }
            RenderError::EmptyRange { start, end } => CliError::EmptyRange { start, end },
            RenderError::Encode(error) => CliError::Encode(error.to_string()),
            RenderError::WorkerGone => CliError::Internal(RenderError::WorkerGone.to_string()),
            other => CliError::Eval(other.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every failure gets a code, and the codes stay apart where the plan
    /// asks them to (`docs/implementation/M3-responsiveness/render-export.md`, unit 3).
    #[test]
    fn each_failure_class_reports_its_own_code() {
        assert_eq!(
            CliError::Load {
                path: "p".into(),
                detail: "x".into()
            }
            .code(),
            EXIT_LOAD
        );
        assert_eq!(CliError::ParamSyntax { raw: "x".into() }.code(), EXIT_PARAM);
        assert_eq!(
            CliError::ParamRejected(ExposedApplyError::Undeclared("x".into())).code(),
            EXIT_PARAM
        );
        assert_eq!(CliError::UnknownComposition("x".into()).code(), EXIT_USAGE);
        assert_eq!(
            CliError::AmbiguousComposition {
                name: "x".into(),
                ids: vec![1, 2]
            }
            .code(),
            EXIT_USAGE
        );
        assert_eq!(CliError::InterruptHandler("x".into()).code(), EXIT_INTERNAL);
        assert_eq!(CliError::CodecNoWriter { format: "vp9" }.code(), EXIT_CODEC);
        assert_eq!(
            CliError::OutputExists {
                first: "a.png".into(),
                total: 3,
                sample: vec!["a.png".into()]
            }
            .code(),
            EXIT_OUTPUT_EXISTS
        );
        assert_eq!(CliError::Eval("x".into()).code(), EXIT_EVAL);
        assert_eq!(CliError::Encode("x".into()).code(), EXIT_ENCODE);
        assert_eq!(CliError::Cancelled.code(), EXIT_CANCELLED);
        assert_eq!(CliError::NotInteractive.code(), EXIT_USAGE);
        assert_eq!(CliError::NotInteractive.id(), "not-interactive");
        let refused = CliError::OutputNotAllowed { path: "x".into() };
        assert_eq!(refused.code(), EXIT_USAGE);
        assert_eq!(refused.id(), "output-not-allowed");
        assert_eq!(CliError::Internal("x".into()).code(), EXIT_INTERNAL);
    }

    /// A worker failure has to land on the class the user can act on, not on
    /// one bucket for "the render did not work".
    #[test]
    fn worker_failures_keep_their_classes_apart() {
        let exists = CliError::from(RenderError::OutputExists {
            sample: vec!["frame_0000.png".into()],
            total: 10,
        });
        assert_eq!(exists.code(), EXIT_OUTPUT_EXISTS);
        assert_eq!(exists.id(), "output-exists");

        let encode = CliError::from(RenderError::Encode(MediaError::EncodeError("disk".into())));
        assert_eq!(encode.code(), EXIT_ENCODE);

        let eval = CliError::from(RenderError::NotAFrame { frame: 4 });
        assert_eq!(eval.code(), EXIT_EVAL);

        assert_eq!(
            CliError::from(RenderError::WorkerGone).code(),
            EXIT_INTERNAL
        );
    }
}
