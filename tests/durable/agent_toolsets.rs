use super::{Database, Error};
use reddington::agent_toolsets::ToolsetChange;

fn change(revision: Option<i64>, tool: &str) -> ToolsetChange {
    ToolsetChange {
        name: "Review".into(),
        tools: vec![tool.into()],
        expected_revision: revision,
    }
}

#[test]
fn only_one_update_of_a_toolset_revision_commits() {
    let database = Database::new();
    let mut first = database.open();
    let mut second = database.open();
    let id = first
        .save_agent_toolset("default", None, change(None, "calculator"))
        .unwrap()
        .id;
    let (one, two) = std::thread::scope(|scope| {
        let one = scope
            .spawn(|| first.save_agent_toolset("default", Some(id), change(Some(1), "todo_list")));
        let two = scope.spawn(|| {
            second.save_agent_toolset("default", Some(id), change(Some(1), "todo_write"))
        });
        (one.join().unwrap(), two.join().unwrap())
    });
    assert!(matches!(
        (&one, &two),
        (Ok(_), Err(Error::Conflict(_))) | (Err(Error::Conflict(_)), Ok(_))
    ));
    assert_eq!(first.agent_toolsets("default").unwrap()[0].revision, 2);
}
