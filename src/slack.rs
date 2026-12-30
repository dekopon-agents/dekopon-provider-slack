use crate::{Cause, PostInput, Refusal, SlackError, WriteKind};
use dekopon_provider_sdk::provider::endpoint::Base;
use dekopon_provider_sdk::provider::{Header, HttpError, HttpErrorCode, Request, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default)]
    error: Value,
}

#[derive(Deserialize)]
struct LookupReply {
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct ContentReply {
    content: String,
}

#[derive(Debug)]
pub struct SlackCode(String);

impl std::fmt::Display for SlackCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Section {
    id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookupResult {
    canvas_id: String,
    sections: Vec<Section>,
}

fn pre_send_error(code: HttpErrorCode) -> HttpError {
    HttpError {
        code,
        message: String::new(),
    }
}

fn transport(write: Option<WriteKind>, code: HttpErrorCode) -> SlackError {
    use HttpErrorCode::*;
    match code {
        InvalidMethod | InvalidUri | InvalidHeader | RequestTooLarge | Denied | HostCallLimit => {
            SlackError::HttpFailed(write, Cause::NotSent(code))
        }
        Dns | Connect | Tls => SlackError::HttpFailed(write, Cause::Transport(code)),
        ResponseTooLarge if write.is_none() => SlackError::TooLarge,
        Timeout | Protocol | ResponseTooLarge | Internal => match write {
            Some(kind) => SlackError::UnknownResult(kind, Cause::Transport(code)),
            None => SlackError::HttpFailed(None, Cause::Transport(code)),
        },
    }
}

fn post(
    base: &Base,
    path: &str,
    body: Value,
    send: &mut impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<Response, HttpError> {
    let uri = base
        .join(path)
        .map_err(|_| pre_send_error(HttpErrorCode::InvalidUri))?;
    let request = Request::new("POST", uri)
        .map_err(|_| pre_send_error(HttpErrorCode::InvalidMethod))?
        .with_header(
            Header::text("content-type", "application/json")
                .map_err(|_| pre_send_error(HttpErrorCode::InvalidHeader))?,
        )
        .with_body(
            serde_json::to_vec(&body).map_err(|_| pre_send_error(HttpErrorCode::InvalidHeader))?,
        );
    send(request)
}

fn rate_limited(write: Option<WriteKind>, headers: &[Header]) -> SlackError {
    let seconds = headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("retry-after"))
        .map(|h| h.value.trim_ascii())
        .filter(|s| !s.is_empty() && s.iter().all(u8::is_ascii_digit))
        .and_then(|s| {
            s.iter().try_fold(0u64, |n, b| {
                n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
            })
        });
    SlackError::RateLimited(write, seconds)
}

fn refusal(write: Option<WriteKind>, error: &Value, headers: &[Header]) -> SlackError {
    let code = error.as_str().filter(|s| {
        (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    });
    let Some(code) = code else {
        return SlackError::Refused(write, Refusal::Unspecified);
    };
    let safe = SlackCode(code.to_owned());
    match (write, code) {
        (_, "ratelimited" | "rate_limited") => rate_limited(write, headers),
        (Some(kind), "fatal_error" | "internal_error" | "service_unavailable") => {
            SlackError::UnknownResult(kind, Cause::Code(safe))
        }
        (Some(WriteKind::Edit), "canvas_editing_locked") => SlackError::EditingLocked,
        (None, "canvas_not_found" | "canvas_deleted") => SlackError::CanvasNotFound(safe),
        (None, "access_denied" | "missing_scope" | "canvas_disabled_user_team") => {
            SlackError::AccessDenied(safe)
        }
        _ => SlackError::Refused(write, Refusal::Code(safe)),
    }
}

fn answer(
    result: Result<Response, HttpError>,
    write: Option<WriteKind>,
) -> Result<Response, SlackError> {
    let response = result.map_err(|e| transport(write, e.code))?;
    match (response.status, write) {
        (200, _) => {}
        (429, _) => return Err(rate_limited(write, &response.headers)),
        (status @ 400..=499, Some(kind)) => {
            return Err(SlackError::Refused(Some(kind), Refusal::Status(status)));
        }
        (status, None) => {
            return Err(SlackError::HttpFailed(write, Cause::Status(status)));
        }
        (status, Some(kind)) => return Err(SlackError::UnknownResult(kind, Cause::Status(status))),
    }
    let unreadable = || match write {
        None => SlackError::InvalidResponse,
        Some(kind) => SlackError::UnknownResult(kind, Cause::Unreadable),
    };
    if !response.body.trim_ascii_start().starts_with(b"{") {
        return Err(unreadable());
    }
    let reply: Reply = serde_json::from_slice(&response.body).map_err(|_| unreadable())?;
    if !reply.ok {
        return Err(refusal(write, &reply.error, &response.headers));
    }
    Ok(response)
}

fn lookup_sections(
    base: &Base,
    canvas_id: &str,
    text: &str,
    send: &mut impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<Vec<Section>, SlackError> {
    let body = json!({"canvas_id": canvas_id, "criteria": {"contains_text": text}});
    let response = answer(
        post(base, "/api/canvases.sections.lookup", body, send),
        None,
    )?;
    let LookupReply { sections } =
        serde_json::from_slice(&response.body).map_err(|_| SlackError::InvalidResponse)?;
    if sections.iter().any(|section| section.id.is_empty()) {
        return Err(SlackError::InvalidResponse);
    }
    Ok(sections)
}

pub fn lookup(
    base: &Base,
    canvas_id: &str,
    text: &str,
    mut send: impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<LookupResult, SlackError> {
    if text.trim().is_empty() {
        return Err(SlackError::InvalidInput);
    }
    let sections = lookup_sections(base, canvas_id, text, &mut send)?;
    if sections.is_empty() {
        return Err(SlackError::NotFound);
    }
    Ok(LookupResult {
        canvas_id: canvas_id.to_owned(),
        sections,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceResult {
    canvas_id: String,
    section_id: String,
}

fn pre_edit(sections: Vec<Section>) -> Result<String, SlackError> {
    match sections.as_slice() {
        [] => Err(SlackError::NotFound),
        [section] => Ok(section.id.clone()),
        _ => Err(SlackError::Ambiguous),
    }
}

fn verify_sections(sections: &[Section], section_id: &str) -> Result<(), SlackError> {
    if sections.iter().any(|section| section.id == section_id) {
        Ok(())
    } else {
        Err(SlackError::AcceptedUnverified)
    }
}

fn is_blank(c: char) -> bool {
    c == ' ' || c == '\t'
}

fn single_block(markdown: &str) -> Result<&str, SlackError> {
    let mut lines = markdown
        .split(['\n', '\r'])
        .map(|line| line.trim_matches(is_blank))
        .filter(|line| !line.is_empty());
    let block = lines.next().ok_or(SlackError::InvalidInput)?;
    if lines.next().is_some() {
        return Err(SlackError::MultipleBlocks);
    }
    Ok(block)
}

fn ends_marker(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(is_blank)
}

fn strip_block_marker(mut line: &str) -> &str {
    while let Some(rest) = line.strip_prefix('>') {
        line = rest.trim_start_matches(is_blank);
    }
    if ['-', '*', '_'].iter().any(|&rule| {
        line.chars().filter(|&c| c == rule).count() >= 3
            && line.chars().all(|c| c == rule || is_blank(c))
    }) {
        return "";
    }
    let hashes = line.len() - line.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) && ends_marker(&line[hashes..]) {
        return line[hashes..].trim_start_matches(is_blank);
    }
    let digits = line.len() - line.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let item = if line.starts_with(['-', '*', '+']) && ends_marker(&line[1..]) {
        Some(&line[1..])
    } else if (1..=9).contains(&digits)
        && line[digits..].starts_with(['.', ')'])
        && ends_marker(&line[digits + 1..])
    {
        Some(&line[digits + 1..])
    } else {
        None
    };
    let Some(item) = item else {
        return line;
    };
    let item = item.trim_start_matches(is_blank);
    ["[ ]", "[x]", "[X]"]
        .iter()
        .find_map(|box_| item.strip_prefix(box_).filter(|rest| ends_marker(rest)))
        .unwrap_or(item)
        .trim_start_matches(is_blank)
}

fn verification_probe(block: &str) -> Result<String, SlackError> {
    let mut probe = String::new();
    let mut longest_len = 0;
    let mut consider = |run: &str| {
        let run = run.trim_matches(is_blank);
        let len = run.chars().count();
        if len > longest_len {
            longest_len = len;
            probe.clear();
            probe.extend(run.chars().take(64));
        }
    };

    let mut run = String::new();
    let mut chars = strip_block_marker(block).chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ']' if chars.peek() == Some(&'(') => {
                chars.by_ref().find(|&c| c == ')');
            }
            '<' => {
                chars.by_ref().find(|&c| c == '>');
            }
            ':' => {
                let name = chars
                    .clone()
                    .take_while(|&c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'))
                    .count();
                if name > 0 && chars.clone().nth(name) == Some(':') {
                    chars.nth(name);
                }
            }
            '*' | '_' | '`' | '~' | '[' | ']' | '>' | '!' | '\\' | '|' | '&' => {}
            c => {
                run.push(c);
                continue;
            }
        }
        consider(&run);
        run.clear();
    }
    consider(&run);
    if !probe.chars().any(char::is_alphanumeric) {
        return Err(SlackError::NoProbe);
    }
    Ok(probe)
}

pub fn replace(
    base: &Base,
    canvas_id: &str,
    section_match: &str,
    markdown: &str,
    mut send: impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<ReplaceResult, SlackError> {
    if section_match.trim().is_empty() {
        return Err(SlackError::InvalidInput);
    }
    let verify_text = verification_probe(single_block(markdown)?)?;
    let id = pre_edit(lookup_sections(base, canvas_id, section_match, &mut send)?)?;
    let body = json!({"canvas_id":canvas_id,"changes":[{"operation":"replace","section_id":id,"document_content":{"type":"markdown","markdown":markdown}}]});
    answer(
        post(base, "/api/canvases.edit", body, &mut send),
        Some(WriteKind::Edit),
    )?;
    let sections = lookup_sections(base, canvas_id, &verify_text, &mut send)
        .map_err(|_| SlackError::AcceptedUnverified)?;
    verify_sections(&sections, &id)?;
    Ok(ReplaceResult {
        canvas_id: canvas_id.to_owned(),
        section_id: id,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadResult {
    canvas_id: String,
    markdown: String,
}

// Slack can't return one section, so this is the whole canvas.
pub fn read(
    base: &Base,
    canvas_id: &str,
    mut send: impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<ReadResult, SlackError> {
    let body = json!({"canvas_id": canvas_id, "content_type": "markdown"});
    let response = answer(
        post(base, "/api/canvases.getContent", body, &mut send),
        None,
    )?;
    let ContentReply { content } =
        serde_json::from_slice(&response.body).map_err(|_| SlackError::InvalidResponse)?;
    Ok(ReadResult {
        canvas_id: canvas_id.to_owned(),
        markdown: content,
    })
}

#[derive(Deserialize, Serialize)]
pub struct PostResult {
    channel: String,
    ts: String,
}

fn valid_ts(ts: &str) -> bool {
    ts.split_once('.').is_some_and(|(seconds, fraction)| {
        !seconds.is_empty()
            && seconds.bytes().all(|b| b.is_ascii_digit())
            && fraction.len() == 6
            && fraction.bytes().all(|b| b.is_ascii_digit())
    })
}

pub fn post_message(
    base: &Base,
    post_channels: Option<&[String]>,
    input: &PostInput,
    mut send: impl FnMut(Request) -> Result<Response, HttpError>,
) -> Result<PostResult, SlackError> {
    if input.channel.trim().is_empty() || input.text.trim().is_empty() {
        return Err(SlackError::InvalidInput);
    }
    let invalid_thread_ts = input.thread_ts.as_ref().filter(|ts| !valid_ts(ts)).cloned();
    if let Some(allowed) = post_channels.filter(|allowed| !allowed.contains(&input.channel)) {
        return Err(SlackError::ChannelNotAllowed {
            channel: input.channel.clone(),
            allowed: allowed.to_vec(),
            invalid_thread_ts,
        });
    }
    if let Some(word) = invalid_thread_ts {
        return Err(SlackError::InvalidTimestamp(word));
    }
    // So <!here> and <url|label> arrive as plain text. Slack still links a bare address.
    let text = input
        .text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let mut body = json!({"channel":input.channel,"text":text});
    if let Some(ts) = &input.thread_ts {
        body["thread_ts"] = json!(ts);
    }
    let response = answer(
        post(base, "/api/chat.postMessage", body, &mut send),
        Some(WriteKind::Post),
    )?;
    let result: PostResult = serde_json::from_slice(&response.body)
        .map_err(|_| SlackError::UnknownResult(WriteKind::Post, Cause::Unreadable))?;
    if result.channel.is_empty() || !valid_ts(&result.ts) {
        return Err(SlackError::UnknownResult(
            WriteKind::Post,
            Cause::Unreadable,
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Failure;

    fn response(value: Value) -> Response {
        Response {
            status: 200,
            headers: vec![],
            body: value.to_string().into_bytes(),
        }
    }

    fn refused(code: &str) -> Response {
        response(json!({"ok":false, "error":code, "needed":"hidden", "provided":"hidden"}))
    }

    fn limited(delay: &str) -> Response {
        let mut reply = status(429, "hidden body");
        reply
            .headers
            .push(Header::text("Retry-After", delay).expect("header"));
        reply
    }

    fn failure(code: HttpErrorCode) -> HttpError {
        HttpError {
            code,
            message: "hidden transport detail".into(),
        }
    }

    fn failed_post(reply: Result<Response, HttpError>) -> SlackError {
        let input = PostInput {
            channel: "C123".into(),
            text: "hello".into(),
            thread_ts: Some("123.000001".into()),
        };
        let mut requests = Vec::new();
        let error = post_message(
            &Base::from_static("https://slack.com"),
            None,
            &input,
            |request| {
                requests.push(request);
                reply.clone()
            },
        )
        .err()
        .expect("post failure");
        assert_eq!(requests.len(), 1);
        assert_request(
            &requests[0],
            "/api/chat.postMessage",
            &json!({"channel":"C123","text":"hello","thread_ts":"123.000001"}),
        );
        error
    }

    fn failed_replace<const N: usize>(replies: [Result<Response, HttpError>; N]) -> SlackError {
        let mut replies = replies.into_iter();
        let mut requests = Vec::new();
        let error = replace(
            &Base::from_static("https://slack.com"),
            "canvas",
            "old",
            "new",
            |request| {
                requests.push(request);
                replies.next().expect("no retry")
            },
        )
        .err()
        .expect("replace failure");
        assert_eq!(requests.len(), N);
        for (request, (path, body)) in requests.iter().zip([
            ("/api/canvases.sections.lookup", json!({"canvas_id":"canvas","criteria":{"contains_text":"old"}})),
            ("/api/canvases.edit", json!({"canvas_id":"canvas","changes":[{"operation":"replace","section_id":"one","document_content":{"type":"markdown","markdown":"new"}}]})),
            ("/api/canvases.sections.lookup", json!({"canvas_id":"canvas","criteria":{"contains_text":"new"}})),
        ]) {
            assert_request(request, path, &body);
        }
        error
    }

    fn matched() -> Response {
        response(json!({"ok":true,"sections":[{"id":"one"}]}))
    }

    fn assert_failure(error: SlackError, code: &str, status: u8, message: &str) {
        assert_eq!(error.code().as_str(), code);
        assert_eq!(error.code().status().get(), status);
        assert_eq!(error.to_string(), message);
    }

    #[test]
    fn native_post_and_edit_report_uncertainty_without_another_request() {
        for (reply, reason) in [
            (
                Ok(refused("internal_error")),
                "Slack answered internal_error.",
            ),
            (
                Ok(response(
                    json!({"ok":false,"error":"fatal_error","sections":"hidden"}),
                )),
                "Slack answered fatal_error.",
            ),
            (
                Ok(refused("service_unavailable")),
                "Slack answered service_unavailable.",
            ),
            (Ok(status(502, "hidden")), "Slack answered 502."),
            (Ok(status(302, "hidden")), "Slack answered 302."),
            (Ok(status(201, r#"{"ok":true}"#)), "Slack answered 201."),
            (Ok(status(200, "not json")), "Couldn't read Slack's answer."),
            (Ok(response(json!({}))), "Couldn't read Slack's answer."),
            (
                Ok(response(json!([false]))),
                "Couldn't read Slack's answer.",
            ),
            (
                Err(failure(HttpErrorCode::Timeout)),
                "Slack didn't answer in time.",
            ),
            (
                Err(failure(HttpErrorCode::Protocol)),
                "Slack request failed (protocol).",
            ),
            (
                Err(failure(HttpErrorCode::Internal)),
                "Slack request failed (internal).",
            ),
            (
                Err(failure(HttpErrorCode::ResponseTooLarge)),
                "Slack request failed (response-too-large).",
            ),
        ] {
            assert_failure(
                failed_post(reply.clone()),
                "unknown-result",
                5,
                &format!(
                    "{reason} The message may have been posted; sending it again could post it twice."
                ),
            );
            assert_failure(
                failed_replace([Ok(matched()), reply]),
                "unknown-result",
                5,
                &format!(
                    "{reason} The canvas may have changed. Run slack canvas read before another edit."
                ),
            );
        }
    }

    #[test]
    fn native_write_refusals_name_the_cause_and_effect_without_retry() {
        for (reply, reason) in [
            (
                Err(failure(HttpErrorCode::Dns)),
                "Couldn't reach Slack (dns).",
            ),
            (
                Err(failure(HttpErrorCode::Connect)),
                "Couldn't reach Slack (connect).",
            ),
            (
                Err(failure(HttpErrorCode::Tls)),
                "Couldn't reach Slack (tls).",
            ),
            (
                Err(failure(HttpErrorCode::Denied)),
                "The request wasn't sent (denied).",
            ),
        ] {
            assert_failure(
                failed_post(reply.clone()),
                "http-failed",
                1,
                &format!("{reason} Nothing was posted."),
            );
            assert_failure(
                failed_replace([Ok(matched()), reply]),
                "http-failed",
                1,
                &format!("{reason} Nothing was changed."),
            );
        }
        assert_failure(
            failed_post(Ok(status(403, "hidden"))),
            "post-refused",
            1,
            "Slack refused the post: 403. Nothing was posted.",
        );
        assert_failure(
            failed_replace([Ok(matched()), Ok(status(403, "hidden"))]),
            "edit-refused",
            1,
            "Slack refused the edit: 403. Nothing was changed.",
        );
        for code in [
            "section_not_found",
            "canvas_locked",
            "canvas_not_found",
            "new_code_2",
            &"a".repeat(64),
        ] {
            assert_failure(
                failed_post(Ok(refused(code))),
                "post-refused",
                1,
                &format!("Slack refused the post: {code}. Nothing was posted."),
            );
            assert_failure(
                failed_replace([Ok(matched()), Ok(refused(code))]),
                "edit-refused",
                1,
                &format!("Slack refused the edit: {code}. Nothing was changed."),
            );
        }
        assert_failure(
            failed_replace([Ok(matched()), Ok(refused("canvas_editing_locked"))]),
            "conflict",
            75,
            "Another edit to this canvas is in progress (canvas_editing_locked). Nothing was changed. Try again shortly.",
        );
    }

    #[test]
    fn native_write_rate_limits_only_report_whole_seconds_without_retry() {
        let mut code = refused("rate_limited");
        code.headers
            .push(Header::text("rEtRy-AfTeR", "1").expect("header"));
        for (reply, wait) in [
            (limited("30"), "Try again after 30 seconds."),
            (limited("0"), "Try again after 0 seconds."),
            (code, "Try again after 1 second."),
            (refused("ratelimited"), "Try again later."),
            (status(429, ""), "Try again later."),
            (limited("30.5"), "Try again later."),
            (limited("+30"), "Try again later."),
            (limited("hidden"), "Try again later."),
            (limited("18446744073709551616"), "Try again later."),
        ] {
            assert_failure(
                failed_post(Ok(reply.clone())),
                "rate-limited",
                75,
                &format!("Slack rate limited this. Nothing was posted. {wait}"),
            );
            assert_failure(
                failed_replace([Ok(matched()), Ok(reply)]),
                "rate-limited",
                75,
                &format!("Slack rate limited this. Nothing was changed. {wait}"),
            );
        }
    }

    #[test]
    fn native_accepted_edit_with_failed_verification_never_sends_a_fourth_request() {
        for reply in [
            Ok(response(json!({"ok":true,"sections":[{"id":"changed"}]}))),
            Ok(response(json!({"ok":true,"sections":[]}))),
            Ok(response(json!({"ok":false,"sections":[{"id":"one"}]}))),
            Ok(status(500, r#"{"ok":true,"sections":[{"id":"one"}]}"#)),
            Ok(limited("30")),
            Err(failure(HttpErrorCode::Connect)),
        ] {
            assert_failure(
                failed_replace([Ok(matched()), Ok(response(json!({"ok":true}))), reply]),
                "accepted-unverified",
                5,
                "Slack accepted the edit but it could not be verified; run canvas read before any further edit",
            );
        }
    }

    #[test]
    fn native_verification_passes_when_the_edited_id_is_one_of_two_matches() {
        for ids in [["other", "edited"], ["edited", "other"]] {
            let sections = ids.map(|id| Section { id: id.into() });
            assert!(verify_sections(&sections, "edited").is_ok());
            assert!(matches!(
                pre_edit(sections.into()),
                Err(SlackError::Ambiguous)
            ));
        }
    }

    #[test]
    fn native_markdown_of_more_than_one_block_refuses_multiple_blocks_and_one_line_is_one_block() {
        for markdown in [
            "## Log\n\nLog line one: synthetic.\n\nmac-verify after 2026-11-07",
            "## Status\nStatus: green",
            "first paragraph\n\nsecond paragraph",
            "- one\n- two",
            "| a | b |\n| --- | --- |\n| 1 | 2 |",
            "first\rsecond",
        ] {
            let error = single_block(markdown).expect_err("more than one block");
            assert!(matches!(error, SlackError::MultipleBlocks));
            assert_eq!(crate::Failure::code(&error).as_str(), "multiple-blocks");
            assert_eq!(crate::Failure::code(&error).status().get(), 2);
        }
        for (markdown, block) in [
            ("mac-verify after 2026-11-07", "mac-verify after 2026-11-07"),
            ("\n  ## Log  \n\n", "## Log"),
            ("- one", "- one"),
        ] {
            assert_eq!(single_block(markdown).expect("one block"), block);
        }
        assert!(matches!(
            single_block(" \n\t\r"),
            Err(SlackError::InvalidInput)
        ));
    }

    #[test]
    fn native_only_spaces_and_tabs_are_blank_so_a_no_break_space_line_is_its_own_block() {
        assert!(matches!(
            single_block("\u{a0}\nmac-verify after 2026-11-07"),
            Err(SlackError::MultipleBlocks)
        ));
        assert_eq!(single_block(" \t\u{a0}\t ").expect("one block"), "\u{a0}");
        assert_eq!(
            single_block("\t \nmac-verify after\t\n \t").expect("one block"),
            "mac-verify after"
        );
    }

    #[test]
    fn native_verification_probe_is_the_longest_plain_text_run_after_the_block_marker() {
        for (block, probe) in [
            ("mac-verify after 2026-11-07", "mac-verify after 2026-11-07"),
            ("## Log", "Log"),
            ("### Log v2", "Log v2"),
            ("#hashtag stays", "#hashtag stays"),
            ("- [x] Ship the fix", "Ship the fix"),
            ("12. Twelfth item", "Twelfth item"),
            ("> > Quoted twice", "Quoted twice"),
            ("Ship **the provider fix** today", "the provider fix"),
            ("ab**éé", "ab"),
            ("ab**ééé", "ééé"),
            ("ab** \téé ", "ab"),
            (
                "See [the release plan](https://example.invalid/a-much-longer-url-path) now",
                "the release plan",
            ),
            (
                "Mail <https://example.invalid/very-long-autolink-path> to Ann",
                "to Ann",
            ),
            ("Status: green :white_check_mark:", "Status"),
        ] {
            assert_eq!(verification_probe(block).expect("probe"), probe, "{block}");
        }
        let block = format!("{}**{}", "x".repeat(65), "é".repeat(66));
        assert_eq!(verification_probe(&block).expect("probe"), "é".repeat(64));
        assert_eq!(
            verification_probe(&"x".repeat(80))
                .expect("probe")
                .chars()
                .count(),
            64
        );
        for block in [
            "---", "* * *", ":tada:", "**", "## ", "##", "######", "-", "*", "+", "1.", "2)", ">",
            "- [ ]", "- [x]", "1. [X]", "- #", "- ## ", "1. ##", "- [ ] #", "## ##", "# #",
            "- - #", "> - #", "...",
        ] {
            assert!(
                matches!(verification_probe(block), Err(SlackError::NoProbe)),
                "{block}"
            );
        }
    }

    #[test]
    fn native_markup_only_block_whose_trailing_space_is_trimmed_refuses_invalid_input_with_zero_requests()
     {
        let base = Base::from_static("https://slack.com");
        for markdown in [
            "## ", "######\t", "- ", "1. ", "- [ ] ", "> ", "- #", "- ## ", "1. ##", "- [ ] #",
            "## ##", "# #", "- - #", "> - #", "...",
        ] {
            let mut requests = Vec::new();
            let result = replace(&base, "canvas", "Log", markdown, |request| {
                requests.push(request);
                Ok(response(json!({"ok":true,"sections":[{"id":"one"}]})))
            });
            assert!(matches!(result, Err(SlackError::NoProbe)), "{markdown:?}");
            assert!(requests.is_empty(), "{markdown:?}");
        }
    }

    #[test]
    fn native_probe_is_checked_after_truncation_so_periods_before_a_late_letter_refuse_with_zero_requests()
     {
        let base = Base::from_static("https://slack.com");
        for markdown in [
            format!("{}a", ".".repeat(64)),
            format!("{} a", ".".repeat(63)),
            format!("## {}1", ".".repeat(64)),
            format!("{}\u{e9}", "\u{2026}".repeat(64)),
        ] {
            assert!(matches!(
                verification_probe(single_block(&markdown).expect("one block")),
                Err(SlackError::NoProbe)
            ));
            let mut requests = Vec::new();
            let result = replace(&base, "canvas", "Log", &markdown, |request| {
                requests.push(request);
                Ok(response(json!({"ok":true,"sections":[{"id":"one"}]})))
            });
            assert!(matches!(result, Err(SlackError::NoProbe)), "{markdown:?}");
            assert!(requests.is_empty(), "{markdown:?}");
        }
    }

    #[test]
    fn native_heading_replacement_verifies_with_the_heading_text_not_its_markup() {
        let base = Base::from_static("https://slack.com");
        let mut requests = Vec::new();
        let result = replace(&base, "canvas", "Log", "## Log v2", |request| {
            requests.push(request);
            Ok(response(match requests.len() {
                2 => json!({"ok":true}),
                _ => json!({"ok":true,"sections":[{"id":"heading"}]}),
            }))
        })
        .expect("replace");
        assert_eq!(result.section_id, "heading");
        assert_eq!(requests.len(), 3);
        for (request, (path, body)) in requests.iter().zip([
            ("/api/canvases.sections.lookup", json!({"canvas_id":"canvas","criteria":{"contains_text":"Log"}})),
            ("/api/canvases.edit", json!({"canvas_id":"canvas","changes":[{"operation":"replace","section_id":"heading","document_content":{"type":"markdown","markdown":"## Log v2"}}]})),
            ("/api/canvases.sections.lookup", json!({"canvas_id":"canvas","criteria":{"contains_text":"Log v2"}})),
        ]) {
            assert_request(request, path, &body);
        }
    }

    fn assert_request(request: &Request, path: &str, body: &Value) {
        assert_eq!(request.uri, format!("https://slack.com{path}"));
        assert_eq!(request.method, "POST");
        assert_eq!(
            &serde_json::from_slice::<Value>(&request.body).expect("body"),
            body
        );
        assert!(
            !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }

    fn status(code: u16, body: &str) -> Response {
        Response {
            status: code,
            headers: vec![],
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn native_read_lookup_and_pre_edit_lookup_report_the_same_failure_after_one_request() {
        let base = Base::from_static("https://slack.com");
        for (reply, code, exit, message) in [
            (
                Ok(status(503, r#"{"ok":true,"content":"hidden"}"#)),
                "http-failed",
                1,
                "Slack answered 503. Try again later.",
            ),
            (
                Ok(refused("internal_error")),
                "http-failed",
                1,
                "Slack refused the request: internal_error.",
            ),
            (
                Ok(refused("ratelimited")),
                "rate-limited",
                75,
                "Slack rate limited this. Try again later.",
            ),
            (
                Ok(limited("30")),
                "rate-limited",
                75,
                "Slack rate limited this. Try again after 30 seconds.",
            ),
            (
                Ok(response(json!({"ok":false}))),
                "http-failed",
                1,
                "Slack refused the request.",
            ),
            (
                Ok(refused("canvas_not_found")),
                "not-found",
                1,
                "Slack can't find the canvas (canvas_not_found)",
            ),
            (
                Ok(refused("canvas_deleted")),
                "not-found",
                1,
                "Slack can't find the canvas (canvas_deleted)",
            ),
            (
                Ok(refused("access_denied")),
                "access-denied",
                1,
                "Slack denied access to the canvas (access_denied).",
            ),
            (
                Ok(refused("missing_scope")),
                "access-denied",
                1,
                "Slack denied access to the canvas (missing_scope).",
            ),
            (
                Ok(refused("canvas_disabled_user_team")),
                "access-denied",
                1,
                "Slack denied access to the canvas (canvas_disabled_user_team).",
            ),
            (
                Ok(status(200, "not json")),
                "invalid-response",
                1,
                "Slack returned an invalid response",
            ),
            (
                Ok(response(json!({"ok":true}))),
                "invalid-response",
                1,
                "Slack returned an invalid response",
            ),
            (
                Ok(response(json!({"ok":true,"content":7}))),
                "invalid-response",
                1,
                "Slack returned an invalid response",
            ),
            (
                Err(failure(HttpErrorCode::ResponseTooLarge)),
                "too-large",
                1,
                "canvas exceeds the response size limit",
            ),
            (
                Err(failure(HttpErrorCode::Timeout)),
                "timeout",
                124,
                "Slack didn't answer in time.",
            ),
            (
                Err(failure(HttpErrorCode::Dns)),
                "http-failed",
                1,
                "Couldn't reach Slack (dns).",
            ),
        ] {
            let mut requests = Vec::new();
            let error = read(&base, "F0SYNTH", |request| {
                requests.push(request);
                reply.clone()
            })
            .err()
            .expect("read failure");
            assert_failure(error, code, exit, message);
            assert_eq!(requests.len(), 1);
            assert_request(
                &requests[0],
                "/api/canvases.getContent",
                &json!({"canvas_id":"F0SYNTH","content_type":"markdown"}),
            );
            requests.clear();
            let error = lookup(&base, "F0SYNTH", "old", |request| {
                requests.push(request);
                reply.clone()
            })
            .err()
            .expect("lookup failure");
            assert_failure(error, code, exit, message);
            assert_eq!(requests.len(), 1);
            assert_request(
                &requests[0],
                "/api/canvases.sections.lookup",
                &json!({"canvas_id":"F0SYNTH","criteria":{"contains_text":"old"}}),
            );
            assert_failure(failed_replace([reply]), code, exit, message);
        }
    }

    #[test]
    fn native_read_lookup_replace_read_cycle_over_a_repeated_heading_edits_only_the_looked_up_block_of_a_synthetic_canvas_not_live_slack()
     {
        let base = Base::from_static("https://slack.com");
        let before_block = "mac-verify before";
        let after_block = "mac-verify after 2026-11-07";
        let mut canvas = [
            ("temp:C:aaa".to_owned(), "# Plan".to_owned()),
            ("temp:C:bbb".to_owned(), "## Log".to_owned()),
            (
                "temp:C:ccc".to_owned(),
                "Log line one: synthetic canvas created.".to_owned(),
            ),
            ("temp:C:ddd".to_owned(), before_block.to_owned()),
            ("temp:C:eee".to_owned(), "## Log".to_owned()),
            (
                "temp:C:fff".to_owned(),
                "Archive: mac-verify after 2026-11-07 was planned.".to_owned(),
            ),
        ];
        let rendered = |canvas: &[(String, String)]| {
            canvas
                .iter()
                .map(|(_, text)| text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let before_canvas = rendered(&canvas);
        let mut requests: Vec<Request> = Vec::new();
        let mut send = |request: Request| -> Result<Response, HttpError> {
            let body: Value = serde_json::from_slice(&request.body).expect("body");
            let path = request
                .uri
                .trim_start_matches("https://slack.com")
                .to_owned();
            requests.push(request);
            Ok(response(match path.as_str() {
                "/api/canvases.getContent" => json!({"ok":true,"content":rendered(&canvas)}),
                "/api/canvases.sections.lookup" => {
                    let needle = body["criteria"]["contains_text"]
                        .as_str()
                        .expect("criteria");
                    let ids: Vec<Value> = canvas
                        .iter()
                        .filter(|(_, text)| text.contains(needle))
                        .map(|(id, _)| json!({"id": id}))
                        .collect();
                    json!({"ok":true,"sections":ids})
                }
                "/api/canvases.edit" => {
                    let change = &body["changes"][0];
                    let id = change["section_id"].as_str().expect("section");
                    let markdown = change["document_content"]["markdown"]
                        .as_str()
                        .expect("markdown");
                    let section = canvas
                        .iter_mut()
                        .find(|(sid, _)| sid == id)
                        .expect("known section");
                    section.1 = markdown.to_owned();
                    json!({"ok":true})
                }
                other => panic!("unexpected path {other}"),
            }))
        };
        let before = read(&base, "F0SYNTH", &mut send).expect("first read");
        let looked_up = lookup(&base, "F0SYNTH", before_block, &mut send).expect("lookup");
        let refused = replace(
            &base,
            "F0SYNTH",
            before_block,
            &format!("## Log\n\nLog line one: synthetic canvas created.\n\n{after_block}"),
            &mut send,
        );
        let replaced =
            replace(&base, "F0SYNTH", before_block, after_block, &mut send).expect("replace");
        let after = read(&base, "F0SYNTH", &mut send).expect("second read");

        assert!(matches!(refused, Err(SlackError::MultipleBlocks)));
        assert_eq!(before.markdown, before_canvas);
        assert_eq!(
            after.markdown,
            before_canvas.replacen(before_block, after_block, 1)
        );
        assert_eq!(after.markdown.matches("## Log").count(), 2);
        assert_eq!(after.markdown.matches(after_block).count(), 2);
        let sections: Vec<&str> = looked_up.sections.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(sections, ["temp:C:ddd"]);
        assert_eq!(replaced.section_id, "temp:C:ddd");
        assert_eq!(requests.len(), 6);
        let read_body = json!({"canvas_id":"F0SYNTH","content_type":"markdown"});
        let lookup_body = json!({"canvas_id":"F0SYNTH","criteria":{"contains_text":before_block}});
        for (request, (path, body)) in requests.iter().zip([
            ("/api/canvases.getContent", read_body.clone()),
            ("/api/canvases.sections.lookup", lookup_body.clone()),
            ("/api/canvases.sections.lookup", lookup_body),
            ("/api/canvases.edit", json!({"canvas_id":"F0SYNTH","changes":[{"operation":"replace","section_id":"temp:C:ddd","document_content":{"type":"markdown","markdown":after_block}}]})),
            ("/api/canvases.sections.lookup", json!({"canvas_id":"F0SYNTH","criteria":{"contains_text":after_block}})),
            ("/api/canvases.getContent", read_body),
        ]) {
            assert_request(request, path, &body);
        }
    }
}
