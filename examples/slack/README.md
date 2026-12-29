# Read one Slack canvas

Start with [lookup and read](policy.cedar) for the `operator` using the `notebook` agent.
The [broker configuration](broker.yaml) registers the local component and sets limits.
The [secret map](secret-map.yaml) binds the agent's default bot credential to exact Slack
API paths per capability. Only the broker adds the bearer header. The limits and bindings
cover both optional writes so that each needs just one extra Cedar permit.

## Check without contacting Slack

From the repository root, [build the component](../../AGENTS.md#build-and-verify) and put
[`dekopon-brokerd`](https://github.com/dekopon-agents/dekopon/releases) on your PATH.
Run the following checks in the same shell.

```sh
umask 077
demo=$(mktemp -d)
cp slack-provider.wasm examples/slack/broker.yaml examples/slack/policy.cedar "$demo/"
sed "s|/run/secrets/slack-bot|$demo/slack-bot|" examples/slack/secret-map.yaml > "$demo/secret-map.yaml"
printf %s offline-placeholder > "$demo/slack-bot"
dekopon-brokerd check "$demo/broker.yaml" --materialized
```

Expect `ok` and warnings that no permit names `slack.canvas.replace` or `slack.post`.
To check one write, run either pair below. Each starts from the read-only policy.

```sh
cat examples/slack/policy.cedar examples/slack/optional/replace.cedar > "$demo/policy.cedar"
dekopon-brokerd check "$demo/broker.yaml" --materialized

cat examples/slack/policy.cedar examples/slack/optional/post.cedar > "$demo/policy.cedar"
dekopon-brokerd check "$demo/broker.yaml" --materialized
```

Expect `ok` with only the other write denied. These checks load the configuration and
credential locally. They cannot establish workspace approval or canvas access.

## Connect a workspace

1. Follow [core's Slack app installation](https://github.com/dekopon-agents/dekopon/blob/main/docs/deploy.md#slack).
   Add the bot scopes below for the operations you choose and reinstall after scope changes.
   Have the owner provision the bot token in a broker-owned file (mode `0600`) at the
   absolute path in the map. A gateway using the same bot independently gains its Slack
   permissions, including canvas edits if enabled. Broker policy cannot restrict that copy.
2. In a private deployment copy, set the gateway UID, Slack team and member IDs in
   `broker.yaml` and configure the gateway to use agent `notebook`. Replace `F0SYNTHCANVAS` and
   `C0EXAMPLE01` in **both** `broker.yaml` and `policy.cedar`. Keep the request forbids
   with the permits. They check each POST before DNS even if a component ignores its settings.
3. Start with `policy.cedar` alone. Append only the selected permits below, repeat
   `dekopon-brokerd check` with `--materialized` on the assembled broker file, then use
   the commands in the agent shell. The write commands change Slack.

| First command | Bot access and optional permit | Expected success |
| --- | --- | --- |
| `slack canvas lookup "Status amber"` | [`canvases:read`](https://docs.slack.dev/reference/methods/canvases.sections.lookup/), share a canvas containing that block with the bot for viewing | Canvas ID and all matching section IDs |
| `slack canvas read` | [`canvases:read`](https://docs.slack.dev/reference/methods/canvases.getContent/), same view access | Canvas ID and the whole canvas as Markdown |
| `slack canvas replace "Status amber" "Status green"` | [replace permit](optional/replace.cedar), keep read access and add [`canvases:write`](https://docs.slack.dev/reference/methods/canvases.edit/) and edit access on that canvas | Canvas ID and verified section ID |
| `slack post C0EXAMPLE01 "Status green"` | [post permit](optional/post.cedar), [`chat:write`](https://docs.slack.dev/reference/methods/chat.postMessage/), invite the bot to the chosen channel and use its ID | Channel ID and message timestamp |

Replace spends its three requests on a fresh lookup, one edit and a verification lookup
under `slack.canvas.replace`. Cedar pins the canvas. The component requires one matching
block and supplies its section ID. After any failure, read before another edit.

For posting alone, omit the `read-canvas` permit and `canvasId`, keep both forbids and
add only the post permit. Keep `postChannels` explicit. Omitting it allows any
channel at the provider layer. An unlisted ID fails before HTTP, and Cedar independently
checks the outgoing channel. This allows top-level posts and thread replies in that channel.
