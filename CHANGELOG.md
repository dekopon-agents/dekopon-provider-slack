# Changelog

## [0.7.0] - 2026-12-30

- Guide Slack setup through the first canvas read in one README (#25)

## [0.6.0] - 2026-12-29

- Show how to pin a Slack canvas and restrict posting to one channel (#24)

## [0.5.0] - 2026-12-29

- Report Slack refusal reasons, retry delays and uncertain writes (#23)

## [0.4.0] - 2026-12-28

- Report Slack component setup failures from the calling tests (#22)

## [0.3.0] - 2026-12-27

- Follow the shared workflows at main (#19)
- Release from main, without a pull request (#20)
- Keep the first longest canvas verification run without `expect` (#21)

## [0.2.5] - 2026-12-22

- New setting `postChannels`: the channel IDs `slack post` may use. A post to any other channel is refused before it is sent, and the refusal names the allowed channels and how to quote the message. Without the setting, nothing changes.
- A third word that isn't a Slack timestamp now says that `THREAD_TS` is optional and how to quote the message.

## [0.2.4] - 2026-12-15

- Release builds are size-optimized: the component is about a third smaller, with no behavior change.

## [0.2.3] - 2026-12-08

- `slack post` escapes &, < and > so the text is posted as written instead of being parsed as Slack markup.
- serde_json 1.0.157 clears RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659.

## [0.2.2] - 2026-12-06

- Update the SDK and test harness to Dekopon 0.106.0 and patched Wasmtime.
- Build releases with wasm-tools 1.264.0.

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.2.1] - 2026-11-07

### Fixed

- `slack canvas replace` refuses Markdown of more than one block (`multiple-blocks`) before any Slack request.
- `slack canvas replace` verification succeeds when the edited section is one of several sections matching the replacement text.
- An edit Slack accepted but that could not be verified fails `accepted-unverified`, telling the caller to read the canvas before any further edit, instead of `unknown-result`.
- `slack canvas replace` and `slack canvas lookup` help say SECTION_MATCH is search text, not a section ID, and MARKDOWN carries only the matched block.

## [0.2.0] - 2026-11-06

### Added

- `slack.canvas.read` (`slack canvas read`) returns the whole owner-pinned canvas as `{canvasId,markdown}`, granted separately from lookup, replace and post. A canvas over the broker's response ceiling is refused by the broker as a byte-limit host rejection, never returned in part, and the provider maps a host response-too-large to `too-large`.

## [0.1.0] - 2026-10-15

### Added

- First release: separately granted `slack.canvas.lookup` and `slack.canvas.replace` against the owner-pinned canvas from `providerSettings.slack.canvasId`, plus separately granted `slack.post` to a caller-supplied channel, optionally in a thread.

### Changed

- A canvas edit or post whose request was refused before it was sent (broker denial, request or size limit, DNS, connect, TLS) fails `http-failed`; `unknown-result` is reserved for timeout, protocol, oversized-response and internal failures after a send.
- An empty canvas lookup query, section match or Markdown fails `invalid-input` with exit status 2 before any HTTP request, instead of `not-found` or exit 1.
- A verification lookup that fails after an accepted canvas edit reports `unknown-result`, since the edit may already have applied.
