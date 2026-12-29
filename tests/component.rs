use dekopon_broker_host::BrokerHostError;
use dekopon_provider_sdk::provider::{Header, Request, Response};
use dekopon_provider_sdk::{CommandRunOutcome, EffectKind, provider};
use dekopon_provider_sdk_testkit::{Harness, HarnessError, HttpScript, Native, Run, conformance};
use dekopon_slack_provider::Slack;
use serde_json::{Value, json};

const CANVAS: &str = "F0SYNTHCANVAS";

macro_rules! component {
    () => {
        std::env::var_os("DEKOPON_PROVIDER_COMPONENT")
            .expect("DEKOPON_PROVIDER_COMPONENT must name the freshly built component")
    };
}

fn assert_read_request(request: &Request, origin: &str) -> Result<(), serde_json::Error> {
    assert_eq!(request.uri, format!("{origin}/api/canvases.getContent"));
    assert_eq!(request.method, "POST");
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body)?,
        json!({"canvas_id":CANVAS,"content_type":"markdown"})
    );
    assert!(
        !request
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

fn reply(value: Value) -> Response {
    Response {
        status: 200,
        headers: vec![],
        body: value.to_string().into_bytes(),
    }
}

#[test]
fn manifest_declares_four_separate_capabilities_with_a_closed_read_only_read()
-> Result<(), Box<dyn std::error::Error>> {
    conformance::<Slack>(component!())?;
    let manifest = provider::manifest::<Slack>()?;
    assert_eq!(manifest.capabilities.len(), 4);
    let read = &manifest.capabilities[3];
    assert_eq!(read.id.as_str(), "slack.canvas.read");
    assert_eq!(read.effect, EffectKind::ReadOnly);
    assert_eq!(read.input_schema["type"], "object");
    assert_eq!(read.input_schema["additionalProperties"], false);
    assert!(
        read.input_schema
            .get("properties")
            .is_none_or(|properties| properties == &json!({}))
    );
    assert_eq!(manifest.capabilities[2].id.as_str(), "slack.post");
    assert_eq!(manifest.capabilities[1].id.as_str(), "slack.canvas.replace");
    assert_eq!(manifest.capabilities[0].id.as_str(), "slack.canvas.lookup");
    assert_eq!(
        manifest.capabilities[0].input_schema["additionalProperties"],
        false
    );
    Ok(())
}

#[test]
fn native_canvas_verbs_propose_typed_inputs_and_read_takes_no_arguments() {
    let args = ["canvas", "lookup", "Status"].map(str::to_owned);
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = provider::command::<Slack>(&args, false)
    else {
        panic!("lookup must propose")
    };
    assert_eq!(capability.as_str(), "slack.canvas.lookup");
    assert_eq!(input, json!({"containsText":"Status"}));
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = provider::command::<Slack>(
        &[
            "canvas".into(),
            "replace".into(),
            "Status".into(),
            "New".into(),
        ],
        false,
    )
    else {
        panic!("replace must propose")
    };
    assert_eq!(capability.as_str(), "slack.canvas.replace");
    assert_eq!(input, json!({"sectionMatch":"Status","markdown":"New"}));
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = provider::command::<Slack>(&["canvas".into(), "read".into()], false)
    else {
        panic!("read must propose")
    };
    assert_eq!(capability.as_str(), "slack.canvas.read");
    assert_eq!(input, json!({}));
    let CommandRunOutcome::Rendered { stdout, status, .. } = provider::command::<Slack>(
        &["canvas".into(), "read".into(), "temp:C:one".into()],
        false,
    ) else {
        panic!("read with an argument must be a usage rejection")
    };
    assert_eq!(status, 2);
    assert!(stdout.is_empty());
}

#[test]
fn native_post_proposes_typed_top_level_and_thread_inputs() {
    for (argv, expected) in [
        (
            vec!["post", "C123", "hello"],
            json!({"channel":"C123","text":"hello"}),
        ),
        (
            vec!["post", "C123", "hello", "123.000001"],
            json!({"channel":"C123","text":"hello","threadTs":"123.000001"}),
        ),
    ] {
        let CommandRunOutcome::Proposed {
            capability, input, ..
        } = provider::command::<Slack>(
            &argv.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            false,
        )
        else {
            panic!("post must propose")
        };
        assert_eq!(capability.as_str(), "slack.post");
        assert_eq!(input, expected);
    }
}

#[test]
fn post_component_sends_one_bounded_message_without_canvas_settings()
-> Result<(), Box<dyn std::error::Error>> {
    for (input, expected_body) in [
        (
            json!({"channel":"C123","text":"hello"}),
            json!({"channel":"C123","text":"hello"}),
        ),
        (
            json!({"channel":"C123","text":"hello","threadTs":"123.000001"}),
            json!({"channel":"C123","text":"hello","thread_ts":"123.000001"}),
        ),
    ] {
        let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
            "slack.com",
            "POST",
            reply(json!({"ok":true,"channel":"C123","ts":"124.000002"})),
        ));
        let origin = harness.origin().expect("script origin").to_owned();
        let output = harness
            .settings(json!({"baseUrl":origin}))
            .call("slack.post", input)?;
        assert_eq!(output.status, 0, "{}", output.stderr);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout)?,
            json!({"channel":"C123","ts":"124.000002"})
        );
        assert_eq!(output.http_calls.len(), 1);
        let request = output.http_request.as_ref().expect("one recorded request");
        assert_eq!(request.uri, format!("{origin}/api/chat.postMessage"));
        assert_eq!(request.method, "POST");
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body)?,
            expected_body
        );
        assert!(
            !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }
    Ok(())
}

#[test]
fn post_component_escapes_ampersand_and_angle_brackets_so_text_renders_literally()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"channel":"C123","ts":"124.000002"})),
    ));
    let origin = harness.origin().expect("script origin").to_owned();
    let output = harness.settings(json!({"baseUrl":origin})).call(
        "slack.post",
        json!({"channel":"C123","text":"Vec<u8> & <!here>"}),
    )?;
    assert_eq!(output.status, 0, "{}", output.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?,
        json!({"channel":"C123","ts":"124.000002"})
    );
    assert_eq!(output.http_calls.len(), 1);
    let request = output.http_request.as_ref().expect("one recorded request");
    assert_eq!(request.uri, format!("{origin}/api/chat.postMessage"));
    assert_eq!(request.method, "POST");
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body)?,
        json!({"channel":"C123","text":"Vec&lt;u8&gt; &amp; &lt;!here&gt;"})
    );
    assert!(
        !request
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

#[test]
fn post_refusal_and_uncertain_response() -> Result<(), Box<dyn std::error::Error>> {
    let unreadable = "Couldn't read Slack's answer. The message may have been posted; sending it again could post it twice.";
    let limited = Response {
        status: 429,
        headers: vec![],
        body: b"hidden".to_vec(),
    };
    let with_delay = Response {
        headers: vec![Header::text("Retry-After", "30")?],
        ..limited.clone()
    };
    for (response, exit, message) in [
        (
            reply(json!({"ok":false,"error":"not_in_channel","needed":"hidden"})),
            1,
            "Slack refused the post: not_in_channel. Nothing was posted.",
        ),
        (
            reply(json!({"ok":false,"error":"internal_error"})),
            5,
            "Slack answered internal_error. The message may have been posted; sending it again could post it twice.",
        ),
        (
            reply(json!({"ok":true,"channel":"C123","ts":"broken"})),
            5,
            unreadable,
        ),
        (reply(json!({"ok":true,"channel":"C123"})), 5, unreadable),
        (
            with_delay,
            75,
            "Slack rate limited this. Nothing was posted. Try again after 30 seconds.",
        ),
        (
            limited,
            75,
            "Slack rate limited this. Nothing was posted. Try again later.",
        ),
    ] {
        let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
            "slack.com",
            "POST",
            response,
        ));
        let origin = harness.origin().expect("script origin").to_owned();
        let output = harness
            .settings(json!({"baseUrl":origin}))
            .call("slack.post", json!({"channel":"C123","text":"hello"}))?;
        assert_eq!(output.status, exit);
        assert_eq!(output.stderr, format!("{message}\n"));
        assert!(output.stdout.is_empty());
        assert_eq!(output.http_calls.len(), 1);
        let request = output.http_request.as_ref().expect("one request");
        assert_eq!(request.uri, format!("{origin}/api/chat.postMessage"));
        assert_eq!(request.method, "POST");
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body)?,
            json!({"channel":"C123","text":"hello"})
        );
        assert!(
            !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }
    Ok(())
}

#[test]
fn native_post_omits_malformed_codes_and_response_details() -> Result<(), Box<dyn std::error::Error>>
{
    for error in [
        json!("a sentence"),
        json!("code\n"),
        json!("a".repeat(65)),
        json!("Mixed"),
        json!("a-b"),
        json!(""),
        json!(42),
    ] {
        let native = Native::<Slack>::new()
            .settings(json!({"canvasId":CANVAS}))
            .http(HttpScript::new(
                "slack.com",
                "POST",
                reply(json!({"ok":false,"error":error,"warning":"hidden"})),
            ));
        let input = json!({"channel":"C123","text":"hello"});
        let output = native.call("slack.post", &input.to_string());
        assert_eq!(output.status, 1);
        assert_eq!(
            output.stderr,
            "Slack refused the post. Nothing was posted.\n"
        );
        assert!(output.stdout.is_empty());
        let requests = native.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].uri, "https://slack.com/api/chat.postMessage");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(serde_json::from_slice::<Value>(&requests[0].body)?, input);
        assert!(
            !requests[0]
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }
    Ok(())
}

#[test]
fn native_post_requires_no_canvas_setting() -> Result<(), Box<dyn std::error::Error>> {
    let native = Native::<Slack>::new().http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"channel":"C123","ts":"124.000002"})),
    ));
    let output = native.call(
        "slack.post",
        &json!({"channel":"C123","text":"hello"}).to_string(),
    );
    assert_eq!(output.status, 0, "{}", output.stderr);
    let requests = native.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].uri, "https://slack.com/api/chat.postMessage");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body)?,
        json!({"channel":"C123","text":"hello"})
    );
    assert!(
        !requests[0]
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

#[test]
fn malformed_thread_timestamp_refuses_before_http() -> Result<(), Box<dyn std::error::Error>> {
    let output = Harness::<Slack>::get(component!()).call(
        "slack.post",
        json!({"channel":"C123","text":"hello","threadTs":"bad"}),
    )?;
    assert_eq!(output.status, 1);
    assert_eq!(
        output.stderr,
        "THREAD_TS `bad` is not a Slack timestamp; THREAD_TS is optional, so leave it out to post at the top of the channel; if it is part of the message, quote the whole message as one argument\n"
    );
    assert!(output.http_calls.is_empty());
    Ok(())
}

fn propose_post(argv: &[&str]) -> Result<Value, CommandRunOutcome> {
    let outcome = provider::command::<Slack>(
        &argv.iter().copied().map(str::to_owned).collect::<Vec<_>>(),
        false,
    );
    let CommandRunOutcome::Proposed {
        capability, input, ..
    } = outcome
    else {
        return Err(outcome);
    };
    assert_eq!(capability.as_str(), "slack.post");
    Ok(input)
}

fn posting_harness(component: impl AsRef<std::path::Path>) -> Option<(Run<Slack>, String)> {
    let harness = Harness::<Slack>::get(component).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"channel":"C0CCN4T1JLQ","ts":"124.000002"})),
    ));
    let origin = harness.origin()?.to_owned();
    Some((harness, origin))
}

#[test]
fn post_outside_post_channels_names_every_allowed_channel_and_sends_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    for (allowed, argv, message) in [
        (
            json!(["C0CCN4T1JLQ"]),
            ["post", "C0CCN4T1JL", "hello"].as_slice(),
            "channel `C0CCN4T1JL` is not allowed; this agent posts to C0CCN4T1JLQ only",
        ),
        (
            json!(["C0CCN4T1JLQ", "C0SECONDCHAN"]),
            ["post", "C0CCN4T1JL", "hello"].as_slice(),
            "channel `C0CCN4T1JL` is not allowed; this agent posts to C0CCN4T1JLQ, C0SECONDCHAN only",
        ),
        (
            json!(["C0CCN4T1JLQ"]),
            ["post", "C0CCN4T1JL", "hello", "world"].as_slice(),
            "channel `C0CCN4T1JL` is not allowed; this agent posts to C0CCN4T1JLQ only; THREAD_TS `world` is not a Slack timestamp; THREAD_TS is optional, so leave it out to post at the top of the channel; if it is part of the message, quote the whole message as one argument",
        ),
    ] {
        let (harness, origin) = posting_harness(component!()).expect("script origin");
        let output = harness
            .settings(json!({"baseUrl":origin,"postChannels":allowed}))
            .call("slack.post", propose_post(argv).expect("post must propose"))?;
        assert_eq!(output.status, 1);
        assert_eq!(output.stderr, format!("{message}\n"));
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}

#[test]
fn post_to_a_listed_channel_posts_as_without_the_setting() -> Result<(), Box<dyn std::error::Error>>
{
    for allowed in [
        json!(["C0CCN4T1JLQ"]),
        json!(["C0SECONDCHAN", "C0CCN4T1JLQ"]),
        Value::Null,
    ] {
        let (harness, origin) = posting_harness(component!()).expect("script origin");
        let output = harness
            .settings(json!({"baseUrl":origin,"postChannels":allowed}))
            .call(
                "slack.post",
                propose_post(&["post", "C0CCN4T1JLQ", "hello"]).expect("post must propose"),
            )?;
        assert_eq!(output.status, 0, "{}", output.stderr);
        assert_eq!(
            serde_json::from_slice::<Value>(&output.stdout)?,
            json!({"channel":"C0CCN4T1JLQ","ts":"124.000002"})
        );
        assert_eq!(output.http_calls.len(), 1);
        let request = output.http_request.as_ref().expect("one recorded request");
        assert_eq!(request.uri, format!("{origin}/api/chat.postMessage"));
        assert_eq!(request.method, "POST");
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body)?,
            json!({"channel":"C0CCN4T1JLQ","text":"hello"})
        );
        assert!(
            !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }
    Ok(())
}

#[test]
fn empty_or_malformed_post_channels_refuse_as_invalid_settings_before_http()
-> Result<(), Box<dyn std::error::Error>> {
    for allowed in [
        json!([]),
        json!([""]),
        json!(["C0CCN4T1JLQ", " "]),
        json!("C0CCN4T1JLQ"),
    ] {
        let (harness, origin) = posting_harness(component!()).expect("script origin");
        let output = harness
            .settings(json!({"baseUrl":origin,"postChannels":allowed}))
            .call(
                "slack.post",
                propose_post(&["post", "C0CCN4T1JLQ", "hello"]).expect("post must propose"),
            )?;
        assert_eq!(output.status, 1);
        assert!(output.stderr.contains("settings"), "{}", output.stderr);
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}

#[test]
fn unquoted_message_is_refused_quoting_its_second_word_not_joined_and_sends_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    let input =
        propose_post(&["post", "C0000000000", "hello", "world"]).expect("post must propose");
    assert_eq!(
        input,
        json!({"channel":"C0000000000","text":"hello","threadTs":"world"})
    );
    let (harness, origin) = posting_harness(component!()).expect("script origin");
    let output = harness
        .settings(json!({"baseUrl":origin}))
        .call("slack.post", input)?;
    assert_eq!(output.status, 1);
    assert_eq!(
        output.stderr,
        "THREAD_TS `world` is not a Slack timestamp; THREAD_TS is optional, so leave it out to post at the top of the channel; if it is part of the message, quote the whole message as one argument\n"
    );
    assert!(output.http_calls.is_empty());
    Ok(())
}

#[test]
fn stray_word_after_quoted_message_is_refused_naming_both_leaving_it_out_and_quoting()
-> Result<(), Box<dyn std::error::Error>> {
    let input =
        propose_post(&["post", "C0000000000", "hello world", "decoy"]).expect("post must propose");
    assert_eq!(
        input,
        json!({"channel":"C0000000000","text":"hello world","threadTs":"decoy"})
    );
    let (harness, origin) = posting_harness(component!()).expect("script origin");
    let output = harness
        .settings(json!({"baseUrl":origin}))
        .call("slack.post", input)?;
    assert_eq!(output.status, 1);
    for part in [
        "THREAD_TS `decoy` is not a Slack timestamp",
        "THREAD_TS is optional, so leave it out to post at the top of the channel",
        "quote the whole message",
    ] {
        assert!(output.stderr.contains(part), "{}", output.stderr);
    }
    assert!(output.http_calls.is_empty());
    assert!(output.http_request.is_none());
    Ok(())
}

#[test]
fn native_post_help_says_thread_ts_is_optional() {
    let CommandRunOutcome::Rendered { stdout, status, .. } =
        provider::command::<Slack>(&["post".into(), "--help".into()], false)
    else {
        panic!("help must render")
    };
    assert_eq!(status, 0);
    assert!(
        stdout.contains("[THREAD_TS]")
            && stdout.contains("Optional; leave it out to post at the top of the channel"),
        "{stdout}"
    );
}

#[test]
fn native_post_help_explains_plain_text_markup_and_quoting() {
    let CommandRunOutcome::Rendered { stdout, status, .. } =
        provider::command::<Slack>(&["post".into(), "--help".into()], false)
    else {
        panic!("help must render")
    };
    assert_eq!(status, 0);
    assert!(
        stdout.contains(
            "Slack mention and link markup such as <url|label> and <!here> is sent as plain text."
        ) && stdout.contains(
            "Quote the whole message as one argument: slack post C0123456789 \"hello world\""
        ),
        "{stdout}"
    );
}

#[test]
fn lookup_returns_every_section_id_without_content() -> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"sections":[{"id":"temp:C:one"},{"id":"temp:C:two"}]})),
    ));
    let origin = harness.origin().expect("script origin").to_owned();
    let output = harness
        .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
        .call("slack.canvas.lookup", json!({"containsText":"Status"}))?;
    assert_eq!(output.status, 0, "{}", output.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?,
        json!({"canvasId":CANVAS,"sections":[{"id":"temp:C:one"},{"id":"temp:C:two"}]})
    );
    assert_eq!(output.http_calls.len(), 1);
    let request = output.http_request.as_ref().expect("one recorded request");
    assert_eq!(request.method, "POST");
    assert_eq!(
        request.uri,
        format!("{origin}/api/canvases.sections.lookup")
    );
    assert!(
        request
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("content-type")
                && header.value == b"application/json")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body)?,
        json!({"canvas_id":CANVAS,"criteria":{"contains_text":"Status"}})
    );
    assert!(
        !request
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

#[test]
fn native_default_origin_is_slack_com() -> Result<(), Box<dyn std::error::Error>> {
    let native = Native::<Slack>::new()
        .settings(json!({"canvasId":CANVAS}))
        .http(HttpScript::new(
            "slack.com",
            "POST",
            reply(json!({"ok":true,"sections":[{"id":"temp:C:one"}]})),
        ));
    let output = native.call(
        "slack.canvas.lookup",
        &json!({"containsText":"Status"}).to_string(),
    );
    assert_eq!(output.status, 0, "{}", output.stderr);
    let requests = native.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(
        requests[0].uri,
        "https://slack.com/api/canvases.sections.lookup"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body)?,
        json!({"canvas_id":CANVAS,"criteria":{"contains_text":"Status"}})
    );
    assert!(
        !requests[0]
            .headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

#[test]
fn malformed_canvas_settings_refuse_before_http() -> Result<(), Box<dyn std::error::Error>> {
    for settings in [
        None,
        Some(json!({"canvasId":null})),
        Some(json!({"canvasId":""})),
        Some(json!({"canvasId":12})),
        Some(json!({"canvasId":CANVAS,"baseUrl":null})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"http://slack.com"})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"https://slack.com/other"})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"https://user@slack.com"})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"https://slack.com:0"})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"https://-slack.com"})),
        Some(json!({"canvasId":CANVAS,"baseUrl":"https://127.0.0.1"})),
    ] {
        let mut harness = Harness::<Slack>::get(component!());
        if let Some(settings) = settings {
            harness = harness.settings(settings);
        }
        let output = harness.call("slack.canvas.lookup", json!({"containsText":"Status"}))?;
        assert_eq!(output.status, 1);
        assert!(output.stderr.contains("settings"), "{}", output.stderr);
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}

#[test]
fn empty_lookup_query_and_replace_match_refuse_before_http()
-> Result<(), Box<dyn std::error::Error>> {
    for (capability, input) in [
        ("slack.canvas.lookup", json!({"containsText":"  "})),
        (
            "slack.canvas.replace",
            json!({"sectionMatch":"  ","markdown":"New"}),
        ),
    ] {
        let output = Harness::<Slack>::get(component!())
            .settings(json!({"canvasId":CANVAS}))
            .call(capability, input)?;
        assert_eq!(output.status, 2, "{}", output.stderr);
        assert!(
            output.stderr.contains("non-empty value"),
            "{}",
            output.stderr
        );
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}

#[test]
fn zero_matches_and_inaccessible_canvas_refuse() -> Result<(), Box<dyn std::error::Error>> {
    for (reply_body, error) in [
        (
            json!({"ok":true,"sections":[]}),
            "no section contains that text",
        ),
        (
            json!({"ok":false,"error":"access_denied"}),
            "Slack denied access to the canvas (access_denied).",
        ),
        (
            json!({"ok":false,"error":"canvas_not_found"}),
            "Slack can't find the canvas (canvas_not_found)",
        ),
        (
            json!({"ok":false,"sections":[{"id":"temp:C:one"}]}),
            "Slack refused the request.",
        ),
    ] {
        let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
            "slack.com",
            "POST",
            reply(reply_body),
        ));
        let origin = harness.origin().expect("script origin").to_owned();
        let output = harness
            .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
            .call("slack.canvas.lookup", json!({"containsText":"Status"}))?;
        assert_eq!(output.status, 1);
        assert_eq!(output.stderr, format!("{error}\n"));
        assert!(output.stdout.is_empty());
        assert_eq!(output.http_calls.len(), 1);
        let request = output.http_request.as_ref().expect("one recorded request");
        assert_eq!(request.method, "POST");
        assert_eq!(
            request.uri,
            format!("{origin}/api/canvases.sections.lookup")
        );
        assert!(
            request
                .headers
                .iter()
                .any(|header| header.name.eq_ignore_ascii_case("content-type")
                    && header.value == b"application/json")
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body)?,
            json!({"canvas_id":CANVAS,"criteria":{"contains_text":"Status"}})
        );
        assert!(
            !request
                .headers
                .iter()
                .any(|header| header.name.eq_ignore_ascii_case("authorization"))
        );
    }
    Ok(())
}

#[test]
fn replace_refuses_before_a_second_request() -> Result<(), Box<dyn std::error::Error>> {
    for (settings, markdown, body, expected_calls, status, message) in [
        (
            json!({"canvasId":null}),
            "New",
            json!({"ok":true,"sections":[{"id":"one"}]}),
            0,
            1,
            "canvas settings are invalid",
        ),
        (
            json!({"canvasId":CANVAS}),
            " \n\t",
            json!({"ok":true,"sections":[{"id":"one"}]}),
            0,
            2,
            "input must have a non-empty value",
        ),
        (
            json!({"canvasId":CANVAS}),
            "---",
            json!({}),
            0,
            2,
            "No letter or digit in the first 64 characters of the longest plain-text run, so the edit couldn't be checked. Nothing was sent.",
        ),
        (
            json!({"canvasId":CANVAS}),
            "New",
            json!({"ok":true,"sections":[]}),
            1,
            1,
            "no section contains that text",
        ),
        (
            json!({"canvasId":CANVAS}),
            "New",
            json!({"ok":true,"sections":[{"id":"one"},{"id":"two"}]}),
            1,
            1,
            "more than one section matched",
        ),
        (
            json!({"canvasId":CANVAS}),
            "New",
            json!({"ok":false,"sections":[{"id":"one"}]}),
            1,
            1,
            "Slack refused the request.",
        ),
    ] {
        let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
            "slack.com",
            "POST",
            reply(body),
        ));
        let origin = harness.origin().expect("script origin").to_owned();
        let mut settings = settings;
        settings["baseUrl"] = json!(origin);
        let output = harness.settings(settings).call(
            "slack.canvas.replace",
            json!({"sectionMatch":"Status","markdown":markdown}),
        )?;
        assert_eq!(output.status, status);
        assert_eq!(output.stderr, format!("{message}\n"));
        assert!(output.stdout.is_empty());
        assert_eq!(output.http_calls.len(), expected_calls);
        if expected_calls == 1 {
            let request = output.http_request.as_ref().expect("lookup request");
            assert_eq!(
                request.uri,
                format!("{origin}/api/canvases.sections.lookup")
            );
            assert_eq!(request.method, "POST");
            assert_eq!(
                serde_json::from_slice::<Value>(&request.body)?,
                json!({"canvas_id":CANVAS,"criteria":{"contains_text":"Status"}})
            );
            assert!(
                !request
                    .headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("authorization"))
            );
        }
    }
    Ok(())
}

#[test]
fn native_single_block_replace_sends_three_requests_and_verifies_with_the_replacement_text()
-> Result<(), Box<dyn std::error::Error>> {
    let native = Native::<Slack>::new()
        .settings(json!({"canvasId":CANVAS}))
        .http(HttpScript::new(
            "slack.com",
            "POST",
            reply(json!({"ok":true,"sections":[{"id":"one"}]})),
        ));
    let markdown = "\n ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789--EXTRA \n";
    let output = native.call(
        "slack.canvas.replace",
        &json!({"sectionMatch":"Status","markdown":markdown}).to_string(),
    );
    assert_eq!(output.status, 0, "{}", output.stderr);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?,
        json!({"canvasId":CANVAS,"sectionId":"one"})
    );
    let requests = native.requests();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.method, "POST");
        assert!(
            !request
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("authorization"))
        );
    }
    assert_eq!(
        requests[0].uri,
        "https://slack.com/api/canvases.sections.lookup"
    );
    assert_eq!(requests[1].uri, "https://slack.com/api/canvases.edit");
    assert_eq!(
        requests[2].uri,
        "https://slack.com/api/canvases.sections.lookup"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body)?,
        json!({"canvas_id":CANVAS,"criteria":{"contains_text":"Status"}})
    );
    let edit: Value = serde_json::from_slice(&requests[1].body)?;
    assert_eq!(
        edit,
        json!({"canvas_id":CANVAS,"changes":[{"operation":"replace","section_id":"one","document_content":{"type":"markdown","markdown":markdown}}]})
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[2].body)?,
        json!({"canvas_id":CANVAS,"criteria":{"contains_text":"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789--"}})
    );
    Ok(())
}

#[test]
fn replace_refuses_multi_block_markdown_before_http_without_echoing_it()
-> Result<(), Box<dyn std::error::Error>> {
    for markdown in [
        "## Log\n\nLog line one: synthetic canvas created.\n\nmac-verify after 2026-11-07",
        "## Log\nmac-verify after 2026-11-07",
        "- first\n- second",
    ] {
        let output = Harness::<Slack>::get(component!())
            .settings(json!({"canvasId":CANVAS}))
            .call(
                "slack.canvas.replace",
                json!({"sectionMatch":"mac-verify before","markdown":markdown}),
            )?;
        assert_eq!(output.status, 2, "{}", output.stderr);
        assert_eq!(
            output.stderr,
            "Markdown must be one block: one non-empty line, with no heading or other block beside it\n"
        );
        assert!(!output.stderr.contains("mac-verify"));
        assert!(output.stdout.is_empty());
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}

#[test]
fn section_id_as_section_match_is_searched_as_text_and_refused_not_found_after_one_lookup()
-> Result<(), Box<dyn std::error::Error>> {
    let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"sections":[]})),
    ));
    let origin = harness.origin().expect("script origin").to_owned();
    let output = harness
        .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
        .call(
            "slack.canvas.replace",
            json!({"sectionMatch":"temp:C:synthetic0001","markdown":"New"}),
        )?;
    assert_eq!(output.status, 1);
    assert_eq!(output.stderr, "no section contains that text\n");
    assert_eq!(output.http_calls.len(), 1);
    let request = output.http_request.as_ref().expect("lookup request");
    assert_eq!(
        request.uri,
        format!("{origin}/api/canvases.sections.lookup")
    );
    assert_eq!(request.method, "POST");
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body)?,
        json!({"canvas_id":CANVAS,"criteria":{"contains_text":"temp:C:synthetic0001"}})
    );
    assert!(
        !request
            .headers
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"))
    );
    Ok(())
}

#[test]
fn native_canvas_help_says_section_match_is_text_markdown_is_one_block_and_lookup_ids_are_not_replace_input()
 {
    let help = |verb: &str| {
        let CommandRunOutcome::Rendered { stdout, status, .. } =
            provider::command::<Slack>(&["canvas".into(), verb.into(), "--help".into()], false)
        else {
            panic!("help must render")
        };
        assert_eq!(status, 0);
        stdout
    };
    let replace = help("replace");
    for phrase in [
        "Text that must appear in exactly one block of the canvas; it is search text, not a section ID",
        "replaces only the matched block; carry only that block's new text, never its surrounding heading or neighbouring blocks",
        "After any failure, run `slack canvas read` before another edit.",
    ] {
        assert!(replace.contains(phrase), "{replace}");
    }
    let lookup = help("lookup");
    assert!(
        lookup.contains("the IDs are for information and are not replace input"),
        "{lookup}"
    );
}

#[test]
fn read_sends_one_markdown_get_content_for_the_pinned_canvas_and_writes_its_markdown()
-> Result<(), Box<dyn std::error::Error>> {
    let markdown = "# Plan\n## Status\nStatus: amber, synthetic.";
    let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"content":markdown})),
    ));
    let origin = harness.origin().expect("script origin").to_owned();
    let output = harness
        .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
        .call("slack.canvas.read", json!({}))?;
    assert_eq!(output.status, 0, "{}", output.stderr);
    assert_eq!(
        output.stdout,
        format!("{}\n", json!({"canvasId":CANVAS,"markdown":markdown})).into_bytes()
    );
    assert_eq!(output.http_calls.len(), 1);
    assert_read_request(output.http_request.as_ref().expect("one request"), &origin)?;
    Ok(())
}

#[test]
fn read_refusals_fail_with_their_message_empty_stdout_and_one_request()
-> Result<(), Box<dyn std::error::Error>> {
    for (status, body, exit, message) in [
        (
            500,
            r#"{"ok":true,"content":"hidden"}"#,
            1,
            "Slack answered 500. Try again later.",
        ),
        (
            200,
            r#"{"ok":false,"error":"ratelimited"}"#,
            75,
            "Slack rate limited this. Try again later.",
        ),
        (
            200,
            r#"{"ok":false,"error":"canvas_not_found"}"#,
            1,
            "Slack can't find the canvas (canvas_not_found)",
        ),
        (
            200,
            r#"{"ok":false,"error":"canvas_deleted"}"#,
            1,
            "Slack can't find the canvas (canvas_deleted)",
        ),
        (
            200,
            r#"{"ok":false,"error":"access_denied"}"#,
            1,
            "Slack denied access to the canvas (access_denied).",
        ),
        (
            200,
            r#"{"ok":false,"error":"missing_scope"}"#,
            1,
            "Slack denied access to the canvas (missing_scope).",
        ),
        (
            200,
            r#"{"ok":false,"error":"canvas_disabled_user_team"}"#,
            1,
            "Slack denied access to the canvas (canvas_disabled_user_team).",
        ),
        (200, "not json", 1, "Slack returned an invalid response"),
        (
            200,
            r#"{"ok":true}"#,
            1,
            "Slack returned an invalid response",
        ),
    ] {
        let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
            "slack.com",
            "POST",
            Response {
                status,
                headers: vec![],
                body: body.as_bytes().to_vec(),
            },
        ));
        let origin = harness.origin().expect("script origin").to_owned();
        let output = harness
            .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
            .call("slack.canvas.read", json!({}))?;
        assert_eq!(output.status, exit);
        assert_eq!(output.stderr, format!("{message}\n"));
        assert!(output.stdout.is_empty());
        assert_eq!(output.http_calls.len(), 1);
        assert_read_request(output.http_request.as_ref().expect("one request"), &origin)?;
    }
    Ok(())
}

#[test]
fn read_over_the_harness_response_cap_is_rejected_by_the_host_not_returned()
-> Result<(), Box<dyn std::error::Error>> {
    let content = "a".repeat(70 * 1024);
    let harness = Harness::<Slack>::get(component!()).http(HttpScript::new(
        "slack.com",
        "POST",
        reply(json!({"ok":true,"content":content})),
    ));
    let origin = harness.origin().expect("script origin").to_owned();
    let result = harness
        .settings(json!({"canvasId":CANVAS,"baseUrl":origin}))
        .call("slack.canvas.read", json!({}));
    let Err(HarnessError::Invocation(failure)) = result else {
        panic!("an over-cap read must be a host rejection")
    };
    let BrokerHostError::HostCallRejected {
        capability, reason, ..
    } = *failure.error
    else {
        panic!("an over-cap read must be HostCallRejected")
    };
    assert_eq!(capability.as_str(), "slack.canvas.read");
    assert_eq!(reason.label(), "byte-limit");
    assert_eq!(failure.http_calls.len(), 1);
    Ok(())
}

#[test]
fn read_without_a_canvas_setting_refuses_before_http() -> Result<(), Box<dyn std::error::Error>> {
    for settings in [
        None,
        Some(json!({"canvasId":null})),
        Some(json!({"canvasId":""})),
    ] {
        let mut harness = Harness::<Slack>::get(component!());
        if let Some(settings) = settings {
            harness = harness.settings(settings);
        }
        let output = harness.call("slack.canvas.read", json!({}))?;
        assert_eq!(output.status, 1);
        assert_eq!(output.stderr, "canvas settings are invalid\n");
        assert!(output.stdout.is_empty());
        assert!(output.http_calls.is_empty());
    }
    Ok(())
}
