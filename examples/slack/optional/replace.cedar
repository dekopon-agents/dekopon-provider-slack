@id("allow-replace")
permit(principal == Dekopon::Principal::"operator",
       action == Dekopon::Action::"slack.canvas.replace",
       resource == Dekopon::Provider::"slack")
when { context.via == "gateway" && context.agent == "notebook" };
