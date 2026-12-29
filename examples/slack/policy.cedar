@id("prompt-notebook")
permit(principal == Dekopon::Principal::"operator",
       action == Dekopon::Action::"agent.prompt",
       resource == Dekopon::Agent::"notebook")
when { context.via == "gateway" };

@id("read-canvas")
permit(principal == Dekopon::Principal::"operator",
       action in [Dekopon::Action::"slack.canvas.lookup",
                  Dekopon::Action::"slack.canvas.read"],
       resource == Dekopon::Provider::"slack")
when { context.via == "gateway" && context.agent == "notebook" };

@id("pinned-canvas")
forbid(principal,
       action in [Dekopon::Action::"slack.canvas.lookup",
                  Dekopon::Action::"slack.canvas.read",
                  Dekopon::Action::"slack.canvas.replace"],
       resource)
when { context has request }
unless {
    context.request.method == "POST" &&
    context.request.url.host == "slack.com" &&
    !(context.request.url has query) &&
    context.request has body &&
    context.request.body has canvas_id &&
    context.request.body.canvas_id == "F0SYNTHCANVAS" && (
        (action == Dekopon::Action::"slack.canvas.read" &&
         context.request.url.path == "/api/canvases.getContent" &&
         context.request.body has content_type &&
         context.request.body.content_type == "markdown") ||
        (action in [Dekopon::Action::"slack.canvas.lookup",
                    Dekopon::Action::"slack.canvas.replace"] &&
         context.request.url.path == "/api/canvases.sections.lookup" &&
         context.request.body has criteria &&
         context.request.body.criteria has contains_text) ||
        (action == Dekopon::Action::"slack.canvas.replace" &&
         context.request.url.path == "/api/canvases.edit" &&
         context.request.body has changes &&
         !context.request.body.changes.isEmpty())
    )
};

@id("one-channel")
forbid(principal, action == Dekopon::Action::"slack.post", resource)
when { context has request }
unless {
    context.request.method == "POST" &&
    context.request.url.host == "slack.com" &&
    context.request.url.path == "/api/chat.postMessage" &&
    !(context.request.url has query) &&
    context.request has body &&
    context.request.body has channel &&
    context.request.body.channel == "C0EXAMPLE01" &&
    context.request.body has text
};
