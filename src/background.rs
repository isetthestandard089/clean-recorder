//! Slow work in other threads, so that the window never waits for it.

use eframe::egui::Context;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// A result that is on its way. Dropping it means nobody wants it any more.
pub struct Soon<T>(Receiver<T>);

impl<T: Send + 'static> Soon<T> {
    /// Draws the next picture as soon as the result is there.
    pub fn new(ctx: &Context, work: impl FnOnce() -> T + Send + 'static) -> Self {
        Self::quiet(ctx, move || (work(), true))
    }

    /// The same for what is looked up all the time: `work` also says whether there is something new to draw.
    pub fn quiet(ctx: &Context, work: impl FnOnce() -> (T, bool) + Send + 'static) -> Self {
        let (tell, answer) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let (result, new) = work();
            if tell.send(result).is_ok() && new {
                ctx.request_repaint();
            }
        });
        Self(answer)
    }

    /// The result once it is there, and only once. Never waits.
    pub fn take(soon: &mut Option<Self>) -> Option<T> {
        let result = match soon.as_ref()?.0.try_recv() {
            Err(TryRecvError::Empty) => return None,
            answer => answer.ok(),
        };
        *soon = None;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait<T: Send + 'static>(soon: &mut Option<Soon<T>>) -> Option<T> {
        let start = Instant::now();
        while soon.is_some() && start.elapsed() < Duration::from_secs(5) {
            if let Some(v) = Soon::take(soon) {
                return Some(v);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }

    #[test]
    fn results_come_once_and_nobody_waits() {
        let (go, gate) = channel::<()>();
        let mut soon = Some(Soon::new(&Context::default(), move || gate.recv().map(|_| 7).unwrap_or(0)));
        assert_eq!(Soon::take(&mut soon), None);
        assert!(soon.is_some());
        go.send(()).unwrap();
        assert_eq!(wait(&mut soon), Some(7));
        assert!(soon.is_none() && Soon::take(&mut soon).is_none());
    }

    #[test]
    fn failed_work_does_not_stay_forever() {
        let mut soon = Some(Soon::<u8>::new(&Context::default(), || std::panic::resume_unwind(Box::new(()))));
        assert_eq!(wait(&mut soon), None);
        assert!(soon.is_none());
    }
}
