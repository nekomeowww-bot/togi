use std::{
  path::{Path, PathBuf},
  process::ExitCode,
  sync::mpsc::{Receiver, RecvTimeoutError, channel},
  time::{Duration, Instant},
};

use notify::{Event, RecursiveMode, Watcher as _};
use togi_cli::build::build;
use togi_syntax::FileKind;

/// One `--max-cycles` tick: the bounded wait for a relevant event. With no
/// `--max-cycles` the watch blocks indefinitely instead of ticking.
const POLL_INTERVAL: Duration = Duration::from_millis(200);

/// Quiet window after the first relevant event during which further events
/// are drained, so a multi-write save rebuilds once, not several times.
const DEBOUNCE: Duration = Duration::from_millis(200);

fn watch_root(path: &Path) -> PathBuf {
  if path.is_dir() {
    let src = path.join("src");
    if src.is_dir() {
      src
    } else {
      path.to_path_buf()
    }
  } else {
    path
      .parent()
      .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
  }
}

fn is_source_path(path: &Path) -> bool {
  path
    .extension()
    .and_then(|ext| ext.to_str())
    .is_some_and(|ext| FileKind::from_extension(ext).is_some())
}

fn is_relevant(event: &Event) -> bool {
  // Access and metadata-only events are excluded: the build itself reads
  // every source, and counting reads (or the atime updates they cause on
  // some backends) would rebuild forever. The old snapshot only tracked
  // length and mtime, so content, rename, create and remove events are
  // the relevant ones.
  let kind_relevant = match event.kind {
    notify::EventKind::Create(_) | notify::EventKind::Remove(_) => true,
    notify::EventKind::Modify(kind) => !matches!(kind, notify::event::ModifyKind::Metadata(_)),
    notify::EventKind::Access(_) | notify::EventKind::Any | notify::EventKind::Other => false,
  };
  kind_relevant && event.paths.iter().any(|p| is_source_path(p))
}

enum WaitOutcome {
  Relevant,
  TimedOut,
  Disconnected,
}

/// Block until an event touches a `.tg`/`.tgx` path. `timeout` bounds the
/// wait when `--max-cycles` is in effect; `None` blocks forever. Events for
/// other paths and notify-level errors are skipped, matching the old
/// tolerance for entries vanishing mid-scan.
fn wait_for_relevant(
  rx: &Receiver<notify::Result<Event>>,
  timeout: Option<Duration>,
) -> WaitOutcome {
  match timeout {
    None => loop {
      match rx.recv() {
        Ok(Ok(event)) if is_relevant(&event) => return WaitOutcome::Relevant,
        Ok(_) => {},
        Err(_) => return WaitOutcome::Disconnected,
      }
    },
    Some(timeout) => {
      let deadline = Instant::now() + timeout;
      loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
          return WaitOutcome::TimedOut;
        }
        match rx.recv_timeout(remaining) {
          Ok(Ok(event)) if is_relevant(&event) => return WaitOutcome::Relevant,
          Ok(_) => {},
          Err(RecvTimeoutError::Timeout) => return WaitOutcome::TimedOut,
          Err(RecvTimeoutError::Disconnected) => return WaitOutcome::Disconnected,
        }
      }
    },
  }
}

/// Drain every event arriving within `DEBOUNCE` of the first relevant one.
fn drain_events(rx: &Receiver<notify::Result<Event>>) {
  let deadline = Instant::now() + DEBOUNCE;
  loop {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
      return;
    }
    match rx.recv_timeout(remaining) {
      Ok(_) => {},
      Err(_) => return,
    }
  }
}

pub fn build_watch(
  path: &Path,
  out_dir: Option<&Path>,
  json: bool,
  max_cycles: Option<usize>,
) -> ExitCode {
  use std::io::Write as _;

  let root = watch_root(path);
  let label = if path.is_dir() {
    root.clone()
  } else {
    path.to_path_buf()
  };
  // Register the watch before the initial build so a change landing during
  // it is queued (as the old pre-build snapshot would have caught it on the
  // next poll) rather than missed.
  let (tx, rx) = channel::<notify::Result<Event>>();
  let mut watcher = match notify::recommended_watcher(tx) {
    Ok(watcher) => watcher,
    Err(error) => {
      eprintln!("error: failed to watch {}: {error}", label.display());
      return ExitCode::from(2);
    },
  };
  if let Err(error) = watcher.watch(&root, RecursiveMode::Recursive) {
    eprintln!("error: failed to watch {}: {error}", label.display());
    return ExitCode::from(2);
  }
  let mut last = build(path, out_dir, json);
  println!("watching {}...", label.display());
  let _ = std::io::stdout().flush();
  if max_cycles == Some(0) {
    return last;
  }
  let mut cycles = 0_usize;
  loop {
    let timeout = max_cycles.map(|_| POLL_INTERVAL);
    match wait_for_relevant(&rx, timeout) {
      WaitOutcome::Relevant => {
        drain_events(&rx);
        last = build(path, out_dir, json);
        println!("rebuilt {}...", label.display());
        let _ = std::io::stdout().flush();
      },
      WaitOutcome::TimedOut => {},
      WaitOutcome::Disconnected => break,
    }
    cycles += 1;
    if max_cycles.is_some_and(|max| cycles >= max) {
      break;
    }
  }
  last
}
