//! Narrow Slack capabilities: a whole-canvas Markdown read of the owner-pinned canvas, but no generic API passthrough.

use dekopon_provider_sdk::provider::endpoint::Base;
use dekopon_provider_sdk::provider::{
    Capability, Code, Failure, Http, HttpErrorCode, Proposal, Provider, Settings, Stdout, Usage,
};
use dekopon_provider_sdk::{EffectKind, RiskLevel};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use std::{fmt, io::Write};

pub mod commands;
mod slack;

pub struct Slack;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlackSettings {
    #[serde(default)]
    canvas_id: Option<String>,
    #[serde(default = "default_base", deserialize_with = "deserialize_base")]
    base_url: Base,
    #[serde(default, deserialize_with = "deserialize_post_channels")]
    post_channels: Option<Vec<String>>,
}

impl SlackSettings {
    fn canvas_id(&self) -> Result<&str, SlackError> {
        self.canvas_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .ok_or(SlackError::InvalidSettings)
    }
}

fn deserialize_post_channels<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let channels = Option::<Vec<String>>::deserialize(deserializer)?;
    if channels
        .as_ref()
        .is_some_and(|channels| channels.is_empty() || channels.iter().any(|c| c.trim().is_empty()))
    {
        return Err(serde::de::Error::custom(
            "postChannels must list at least one non-empty channel ID",
        ));
    }
    Ok(channels)
}

fn default_base() -> Base {
    Base::from_static("https://slack.com")
}

fn deserialize_base<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Base, D::Error> {
    let value = String::deserialize(deserializer)?;
    let authority = value
        .strip_prefix("https://")
        .ok_or_else(|| serde::de::Error::custom("invalid Slack base URL"))?;
    let (host, port) = authority
        .split_once(':')
        .map_or((authority, None), |(host, port)| (host, Some(port)));
    let valid_host = !host.is_empty()
        && host.len() <= 253
        && host.bytes().any(|byte| byte.is_ascii_alphabetic())
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                && label
                    .as_bytes()
                    .first()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
        });
    let valid_port = port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    if !valid_host || !valid_port {
        return Err(serde::de::Error::custom("invalid Slack base URL"));
    }
    Base::parse(&value).map_err(|_| serde::de::Error::custom("invalid Slack base URL"))
}

impl Provider for Slack {
    const ID: &'static str = "slack";
    const COMMAND_WORDS: &'static [&'static str] = &["slack"];
    const DESCRIPTION: &'static str = "Narrow Slack canvas and message operations";
    type Args = commands::Args;
    type Capabilities = (Lookup, Replace, Post, Read);

    fn propose(args: Self::Args, _stdin_piped: bool) -> Result<Proposal<Self>, Usage> {
        commands::propose(args)
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LookupInput {
    pub contains_text: String,
}

pub struct Lookup;
impl Capability for Lookup {
    type Provider = Slack;
    const NAME: &'static str = "canvas.lookup";
    const DESCRIPTION: &'static str =
        "Find every matching section ID on the owner-pinned canvas; does not read content";
    const EFFECT: EffectKind = EffectKind::ReadOnly;
    const RISK: RiskLevel = RiskLevel::Low;
    type Input = LookupInput;
    type Needs = (Settings<SlackSettings>, Http);
    type Error = SlackError;

    fn run(
        input: Self::Input,
        (settings, http): Self::Needs,
        out: &mut Stdout,
    ) -> Result<(), Self::Error> {
        let settings = settings.into_inner();
        let canvas_id = settings.canvas_id()?;
        let result = slack::lookup(
            &settings.base_url,
            canvas_id,
            &input.contains_text,
            |request| http.send(request),
        )?;
        serde_json::to_writer(&mut *out, &result).map_err(|_| SlackError::InvalidResponse)?;
        out.write_all(b"\n")
            .map_err(|_| SlackError::InvalidResponse)?;
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReplaceInput {
    pub section_match: String,
    pub markdown: String,
}

pub struct Replace;
impl Capability for Replace {
    type Provider = Slack;
    const NAME: &'static str = "canvas.replace";
    const DESCRIPTION: &'static str =
        "Replace one freshly looked-up section on the owner-pinned canvas";
    const EFFECT: EffectKind = EffectKind::ExternalWrite;
    const RISK: RiskLevel = RiskLevel::High;
    type Input = ReplaceInput;
    type Needs = (Settings<SlackSettings>, Http);
    type Error = SlackError;

    fn run(
        input: Self::Input,
        (settings, http): Self::Needs,
        out: &mut Stdout,
    ) -> Result<(), Self::Error> {
        let settings = settings.into_inner();
        let result = slack::replace(
            &settings.base_url,
            settings.canvas_id()?,
            &input.section_match,
            &input.markdown,
            |request| http.send(request),
        )?;
        serde_json::to_writer(&mut *out, &result).map_err(|_| SlackError::InvalidResponse)?;
        out.write_all(b"\n")
            .map_err(|_| SlackError::InvalidResponse)?;
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PostInput {
    pub channel: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_ts: Option<String>,
}

pub struct Post;
impl Capability for Post {
    type Provider = Slack;
    const NAME: &'static str = "post";
    const DESCRIPTION: &'static str = "Post a message to a channel, optionally in a thread";
    const EFFECT: EffectKind = EffectKind::ExternalWrite;
    const RISK: RiskLevel = RiskLevel::High;
    type Input = PostInput;
    type Needs = (Settings<SlackSettings>, Http);
    type Error = SlackError;

    fn run(
        input: Self::Input,
        (settings, http): Self::Needs,
        out: &mut Stdout,
    ) -> Result<(), Self::Error> {
        let settings = settings.into_inner();
        let result = slack::post_message(
            &settings.base_url,
            settings.post_channels.as_deref(),
            &input,
            |request| http.send(request),
        )?;
        serde_json::to_writer(&mut *out, &result).map_err(|_| SlackError::InvalidResponse)?;
        out.write_all(b"\n")
            .map_err(|_| SlackError::InvalidResponse)?;
        Ok(())
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadInput {}

pub struct Read;
impl Capability for Read {
    type Provider = Slack;
    const NAME: &'static str = "canvas.read";
    const DESCRIPTION: &'static str =
        "Read the whole owner-pinned canvas as Markdown; edits go through canvas.replace";
    const EFFECT: EffectKind = EffectKind::ReadOnly;
    const RISK: RiskLevel = RiskLevel::Medium;
    type Input = ReadInput;
    type Needs = (Settings<SlackSettings>, Http);
    type Error = SlackError;

    fn run(
        _input: Self::Input,
        (settings, http): Self::Needs,
        out: &mut Stdout,
    ) -> Result<(), Self::Error> {
        let settings = settings.into_inner();
        let result = slack::read(&settings.base_url, settings.canvas_id()?, |request| {
            http.send(request)
        })?;
        serde_json::to_writer(&mut *out, &result).map_err(|_| SlackError::InvalidResponse)?;
        out.write_all(b"\n")
            .map_err(|_| SlackError::InvalidResponse)?;
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum WriteKind {
    Post,
    Edit,
}

impl WriteKind {
    fn no_effect(self) -> &'static str {
        match self {
            Self::Post => "Nothing was posted.",
            Self::Edit => "Nothing was changed.",
        }
    }
}

#[derive(Debug)]
pub enum Cause {
    Status(u16),
    Code(slack::SlackCode),
    NotSent(HttpErrorCode),
    Transport(HttpErrorCode),
    Unreadable,
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status(status) => write!(f, "Slack answered {status}."),
            Self::Code(code) => write!(f, "Slack answered {code}."),
            Self::Transport(HttpErrorCode::Timeout) => f.write_str("Slack didn't answer in time."),
            Self::Transport(
                code @ (HttpErrorCode::Dns | HttpErrorCode::Connect | HttpErrorCode::Tls),
            ) => write!(f, "Couldn't reach Slack ({code})."),
            Self::Transport(code) => write!(f, "Slack request failed ({code})."),
            Self::NotSent(code) => write!(f, "The request wasn't sent ({code})."),
            Self::Unreadable => f.write_str("Couldn't read Slack's answer."),
        }
    }
}

#[derive(Debug)]
pub enum Refusal {
    Status(u16),
    Code(slack::SlackCode),
    Unspecified,
}

#[derive(Debug)]
pub enum SlackError {
    InvalidSettings,
    InvalidInput,
    InvalidResponse,
    NotFound,
    Ambiguous,
    NoProbe,
    CanvasNotFound(slack::SlackCode),
    EditingLocked,
    RateLimited(Option<WriteKind>, Option<u64>),
    UnknownResult(WriteKind, Cause),
    AcceptedUnverified,
    MultipleBlocks,
    AccessDenied(slack::SlackCode),
    HttpFailed(Option<WriteKind>, Cause),
    InvalidTimestamp(String),
    ChannelNotAllowed {
        channel: String,
        allowed: Vec<String>,
        invalid_thread_ts: Option<String>,
    },
    Refused(Option<WriteKind>, Refusal),
    TooLarge,
}
impl fmt::Display for SlackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidSettings => "canvas settings are invalid",
            Self::InvalidInput => "input must have a non-empty value",
            Self::InvalidResponse => "Slack returned an invalid response",
            Self::NotFound => "no section contains that text",
            Self::CanvasNotFound(code) => return write!(f, "Slack can't find the canvas ({code})"),
            Self::NoProbe => "No letter or digit in the first 64 characters of the longest plain-text run, so the edit couldn't be checked. Nothing was sent.",
            Self::Ambiguous => "more than one section matched",
            Self::EditingLocked => "Another edit to this canvas is in progress (canvas_editing_locked). Nothing was changed. Try again shortly.",
            Self::RateLimited(write, seconds) => {
                f.write_str("Slack rate limited this.")?;
                if let Some(kind) = write {
                    write!(f, " {}", kind.no_effect())?;
                }
                return match seconds {
                    Some(1) => f.write_str(" Try again after 1 second."),
                    Some(n) => write!(f, " Try again after {n} seconds."),
                    None => f.write_str(" Try again later."),
                };
            }
            Self::UnknownResult(kind, cause) => {
                write!(f, "{cause} ")?;
                return f.write_str(match kind {
                    WriteKind::Post => "The message may have been posted; sending it again could post it twice.",
                    WriteKind::Edit => "The canvas may have changed. Run slack canvas read before another edit.",
                });
            }
            Self::AcceptedUnverified => {
                "Slack accepted the edit but it could not be verified; run canvas read before any further edit"
            }
            Self::MultipleBlocks => {
                "Markdown must be one block: one non-empty line, with no heading or other block beside it"
            }
            Self::AccessDenied(code) => return write!(f, "Slack denied access to the canvas ({code})."),
            Self::HttpFailed(write, cause) => {
                write!(f, "{cause}")?;
                if let Some(kind) = write {
                    return write!(f, " {}", kind.no_effect());
                }
                if let Cause::Status(500..=599) = cause {
                    f.write_str(" Try again later.")?;
                }
                return Ok(());
            }
            Self::InvalidTimestamp(word) => return not_a_timestamp(f, word),
            Self::ChannelNotAllowed {
                channel,
                allowed,
                invalid_thread_ts,
            } => {
                write!(
                    f,
                    "channel `{}` is not allowed; this agent posts to {} only",
                    channel.escape_debug(),
                    allowed.join(", ")
                )?;
                return match invalid_thread_ts {
                    Some(word) => {
                        f.write_str("; ")?;
                        not_a_timestamp(f, word)
                    }
                    None => Ok(()),
                };
            }
            Self::Refused(write, code) => {
                f.write_str(match write {
                    Some(WriteKind::Post) => "Slack refused the post",
                    Some(WriteKind::Edit) => "Slack refused the edit",
                    None => "Slack refused the request",
                })?;
                match code {
                    Refusal::Status(status) => write!(f, ": {status}")?,
                    Refusal::Code(code) => write!(f, ": {code}")?,
                    Refusal::Unspecified => {}
                }
                f.write_str(".")?;
                if let Some(kind) = write {
                    write!(f, " {}", kind.no_effect())?;
                }
                return Ok(());
            }
            Self::TooLarge => "canvas exceeds the response size limit",
        })
    }
}

fn not_a_timestamp(f: &mut fmt::Formatter<'_>, word: &str) -> fmt::Result {
    write!(
        f,
        "THREAD_TS `{}` is not a Slack timestamp; THREAD_TS is optional, so leave it out to post at the top of the channel; if it is part of the message, quote the whole message as one argument",
        word.escape_debug()
    )
}

impl Failure for SlackError {
    fn code(&self) -> Code {
        match self {
            Self::InvalidSettings => Code::INVALID_SETTINGS,
            Self::InvalidInput | Self::NoProbe => Code::INVALID_INPUT,
            Self::InvalidResponse => Code::new("invalid-response"),
            Self::NotFound | Self::CanvasNotFound(_) => Code::new("not-found"),
            Self::Ambiguous => Code::new("ambiguous"),
            Self::EditingLocked => Code::new("conflict").exiting(75),
            Self::RateLimited(..) => Code::new("rate-limited").exiting(75),
            Self::UnknownResult(..) => Code::new("unknown-result").exiting(5),
            Self::AcceptedUnverified => Code::new("accepted-unverified").exiting(5),
            Self::MultipleBlocks => Code::new("multiple-blocks").exiting(2),
            Self::AccessDenied(_) => Code::new("access-denied"),
            Self::HttpFailed(None, Cause::Transport(HttpErrorCode::Timeout)) => {
                Code::new("timeout").exiting(124)
            }
            Self::HttpFailed(..) | Self::Refused(None, _) => Code::new("http-failed"),
            Self::InvalidTimestamp(_) => Code::new("invalid-timestamp"),
            Self::ChannelNotAllowed { .. } => Code::new("channel-not-allowed"),
            Self::Refused(Some(WriteKind::Post), _) => Code::new("post-refused"),
            Self::Refused(Some(WriteKind::Edit), _) => Code::new("edit-refused"),
            Self::TooLarge => Code::new("too-large"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{SlackError, SlackSettings};
    use dekopon_provider_sdk::provider::{Code, Failure};

    #[test]
    fn native_empty_canvas_setting_returns_typed_invalid_settings() {
        let settings: SlackSettings =
            serde_json::from_str(r#"{"canvasId":""}"#).expect("settings shape");
        let error = settings.canvas_id().expect_err("empty canvas ID");
        assert!(matches!(error, SlackError::InvalidSettings));
        assert_eq!(error.code(), Code::INVALID_SETTINGS);
    }
}

#[allow(unsafe_code)]
mod export {
    dekopon_provider_sdk::export!(super::Slack);
}
