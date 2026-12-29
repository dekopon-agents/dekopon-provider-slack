@id("allow-post")
permit(principal == Dekopon::Principal::"operator",
       action == Dekopon::Action::"slack.post",
       resource == Dekopon::Provider::"slack")
when { context.via == "gateway" && context.agent == "notebook" };
