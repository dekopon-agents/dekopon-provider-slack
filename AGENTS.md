# Guidance for coding agents

[Core's guidance](https://github.com/dekopon-agents/dekopon/blob/main/AGENTS.md) applies here too. This
file has only what's particular to `slack`.

- The component never sets `authorization`, and no input, output or error carries any part of a token. The
  broker adds the login to the request.
- The canvas and the server are the owner's settings, never input, and there is no general call to Slack's
  API: each operation is a capability of its own, so that permitting one never permits another.
- An edit names one block, looked up fresh in the same call. Never add an edit of the whole canvas.
- The plugin keeps to `canvasId` and `postChannels`, and the `forbid` rules in `examples/slack/policy.cedar`
  hold even if it doesn't. Keep both, and when a request changes, change the rules in the same pull request.
- A test of the component fails when `DEKOPON_PROVIDER_COMPONENT` is missing. Never skip it.
  A native-only test says `native` in its name.
- For every request, check the full address, HTTP method, body and absence of guest `authorization`.
  Check the request count too.
- Versions stay as they are on `main`. The "Release from main" workflow sets them, and each release needs
  the owner's yes.

The tests need the built component. CI also runs the format, lint and licence checks in
[provider-workflows](https://github.com/dekopon-agents/provider-workflows).

```console
git clone --depth 1 https://github.com/dekopon-agents/provider-workflows ../provider-workflows
../provider-workflows/build.sh
DEKOPON_PROVIDER_COMPONENT="$PWD/slack-provider.wasm" cargo test --locked
```
