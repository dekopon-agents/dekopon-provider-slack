# Slack canvas and posts for Dekopon

Gives a [Dekopon](https://github.com/dekopon-agents/dekopon) agent `slack`: read one canvas you name,
replace one block of it, and post in the channels you list. You permit each by itself. The agent can't
choose another canvas and never sees the token. To read or answer in the chat the agent is already in,
use the [chat plugin](https://github.com/dekopon-agents/dekopon-provider-chat).

## In Slack

You need a Slack app with a bot token: make one as [Dekopon's guide](https://github.com/dekopon-agents/dekopon/blob/main/docs/deploy.md#slack)
says. Under **OAuth & Permissions**, give the bot what you mean to use:

- To read the canvas: `canvases:read`, and share the canvas with the bot.
- To change it: also `canvases:write`, and share the canvas so that the bot can edit.
- To post: `chat:write`, and invite the bot to the channel.

Reinstall the app after adding a permission.

## Try it

You need [`dekopon-brokerd` and `dekopon-console`](https://github.com/dekopon-agents/dekopon#install) 0.134.0
or later on your path.
Put your canvas's ID in the first line. It is the last part of the canvas's link and starts with `F`.

```sh
canvas=F0123456789
git clone --depth 1 https://github.com/dekopon-agents/dekopon-provider-slack
cd dekopon-provider-slack/examples/slack
run=$(mktemp -d /tmp/slack.XXXXXXXX)
base=https://github.com/dekopon-agents/dekopon-provider-slack/releases/latest/download
curl -fsSL -o "$run/slack-provider.wasm" "$base/slack-provider.wasm"
sed "s/uid: 65533/uid: $(id -u)/; s/F0SYNTHCANVAS/$canvas/" broker.yaml >"$run/broker.yaml"
sed "s/F0SYNTHCANVAS/$canvas/" policy.cedar >"$run/policy.cedar"
sed "s|/run/secrets|$run|" secret-map.yaml >"$run/secret-map.yaml"
cat >"$run/agents.yaml" <<'EOF'
apiVersion: dekopon.dev/v1alpha1
kind: Agent
metadata: {name: notebook}
spec: {description: Reads one canvas, enabled: true, instructions: Read the canvas., modelClass: reasoning}
EOF
cd "$run" && chmod 600 * && pwd
```

The next command asks for the bot token, which starts with `xoxb-`. The last one keeps running. The check
warns that nothing permits an edit or a post yet.

```sh
dekopon-brokerd --config broker.yaml secret set drn:secret:slack/bot
dekopon-brokerd check --materialized broker.yaml
dekopon-brokerd --config broker.yaml
```

In a second terminal, go to the directory `pwd` printed and read the canvas.

```sh
dekopon-console run --config agents.yaml --socket "$PWD/broker.sock" \
  --subject drn:slack:user:t0example:u0example --agent notebook 'slack canvas read'
```

When you're done, press Ctrl-C in the first terminal and delete the directory. The token is in it.

## Use your own

Copy the grants from [broker.yaml](examples/slack/broker.yaml), [policy.cedar](examples/slack/policy.cedar)
and the [secret map](examples/slack/secret-map.yaml) into your broker's files, with your own names for the
agent, the person and the gateway, route your Slack chat to that agent in the gateway, and
[install the plugin by its digest](https://dekopon-agents.github.io/providers/ship/#install).

- To let the agent edit or post, add [replace.cedar](examples/slack/optional/replace.cedar) or
  [post.cedar](examples/slack/optional/post.cedar).
- Put your canvas in place of `F0SYNTHCANVAS` and your channel in place of `C0EXAMPLE01`, in **both**
  `broker.yaml` and `policy.cedar`.
- For posting alone, omit the `read-canvas` permit and `canvasId`, keep `postChannels` and both forbids,
  and add only the post permit.
- Keep the two `forbid` rules. They check each request on its way out, so the canvas and the channel hold
  even if the plugin has a fault.

## What it leaves open

- If your gateway uses the same bot token, it gains these Slack permissions too, and the broker can't
  hold that copy back.
- What people write in the canvas goes to the agent, and can steer it.
- An edit isn't locked. Somebody who changes the same block at the same moment can lose their change.
- Slack doesn't promise that a block keeps its ID after an edit. When it doesn't, the agent hears that
  Slack accepted the edit and that it couldn't be checked.
- Permission to post covers the whole channel, inside every thread too.

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), as you choose.

Report a security hole [privately, in the main repository](https://github.com/dekopon-agents/dekopon/security/advisories/new),
not in a public issue.
