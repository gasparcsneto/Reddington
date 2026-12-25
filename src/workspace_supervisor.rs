//! Local supervisor that fires due schedule-bound autonomous routines.
use crate::{Store, db, now_ms};
use std::time::Duration;

pub async fn run(store: Store) {
    loop {
        let due = db(store.clone(), |store| store.due_schedule_routines(now_ms())).await;
        match due {
            Ok(routines) => {
                for routine in routines {
                    let id = routine.id.clone();
                    if db(store.clone(), move |store| {
                        store.run_workspace_routine(&id, "schedule", Default::default(), now_ms())
                    })
                    .await
                    .is_err()
                    {
                        eprintln!("workspace routine schedule could not start");
                    }
                }
            }
            Err(_) => eprintln!("workspace routine supervisor could not scan"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
