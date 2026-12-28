//! How long nothing has happened, as a sign that nothing will.

use std::time::Duration;

/// Ends once this time has passed.
pub(crate) async fn passes(time: Duration) {
    tokio::time::sleep(time).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn time_in_which_the_machine_stood_still_does_not_count() {
        let stands_still = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            // Nothing else runs meanwhile, neither here nor in a service.
            std::thread::sleep(Duration::from_millis(900));
            Instant::now()
        };
        let quiet = async {
            passes(Duration::from_millis(500)).await;
            Instant::now()
        };
        let (moved_again, ended) = tokio::join!(stands_still, quiet);
        let since = ended.duration_since(moved_again);
        assert!(since >= Duration::from_millis(400), "{since:?}");
    }

    #[tokio::test]
    async fn time_that_passes_as_it_should_all_counts() {
        let began = Instant::now();
        passes(Duration::from_millis(250)).await;
        assert!(began.elapsed() >= Duration::from_millis(250));
        passes(Duration::ZERO).await;
    }
}
