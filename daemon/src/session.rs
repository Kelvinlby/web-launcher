//! Carries the game's stream to one browser page, and the page's input back. The game does not notice pages coming and
//! going: its stream is always read, and `Mirror` remembers what a page that joins later needs.
//!
//! A page joins in rounds. Each gives it what it lacks as of some moment while the game goes on, so each round is smaller
//! than the last. When little is missing, the thread that reads the game adds the rest between two frames and from then
//! on sends the stream itself. A page that falls too far behind goes back to rounds instead of holding up the game.
use crate::mirror::{Known, Mirror, catch_up};
use crate::pace::Pace;
use crate::packer::{Compressor, Packer, Prepared, Reader};
use crate::protocol::{Record, op, read_chunk, records};
use std::fs::{File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;

/// A piece of the stream and when it may arrive.
pub type Piece = (Instant, Vec<u8>);
/// A number the page makes up, which ties its input to its stream.
pub type Viewer = u32;

/// A page that acknowledges no frame for this long goes back to catching up, and the game runs on.
const PATIENCE: Duration = Duration::from_millis(500);
/// A page that is silent for this long while catching up is gone.
const LOST: Duration = Duration::from_secs(60);
/// Compressed bytes that may wait for the network while a page catches up.
const MOST_WAITING: usize = 4 << 20;
/// A round this small ends the catching up; so does the last of a few.
const SMALL: usize = 1 << 20;
const MOST_ROUNDS: u32 = 6;

/// Why a stream ends, as the page is told.
enum End {
    TakenOver = 1,
    GameOver = 2,
    SignedOut = 3,
}

/// What we tell the game, besides passing on input: see Input.java.
const RELEASE_ALL: u32 = 6;
const DETACHED: u32 = 7;

#[derive(Default)]
pub struct Stats {
    pub frames: AtomicU64,
    pub bytes: AtomicU64,
    pub encode_us: AtomicU64,
    pub compress_us: AtomicU64,
}

/// A page and all that belongs to its stream.
struct Page {
    id: Viewer,
    to: UnboundedSender<Piece>,
    waiting: Arc<AtomicUsize>,
    compressor: Compressor,
    packer: Packer,
    known: Known,
    frames: u32,
    rounds: u32,
}

#[derive(Default)]
struct State {
    /// The page that watches and plays: the newest one.
    viewer: Option<Viewer>,
    /// It has nearly everything and waits for the next frame.
    ready: Option<Page>,
    game: Option<Arc<UnixStream>>,
    pace: Option<Pace>,
    /// The last round the page says it has.
    synced: u32,
}

/// For the game: input from a page, or what we have to say ourselves.
struct Message {
    from: Option<Viewer>,
    due: Instant,
    bytes: Vec<u8>,
}

pub struct Session {
    state: Mutex<State>,
    changed: Condvar,
    mirror: Mutex<Mirror>,
    input: SyncSender<Message>,
    pub stats: Stats,
    pub watched: AtomicBool,
    /// One-way network delay to imitate.
    delay: Duration,
}

/// Reads a capture made with `measure --capture`.
pub fn open_capture(path: &Path) -> io::Result<impl Read + use<>> {
    let mut decoder = zstd::stream::read::Decoder::new(File::open(path)?)?;
    decoder.window_log_max(27)?;
    Ok(decoder)
}

/// Listens where the game connects. Only this user may.
pub fn listen(path: &Path) -> io::Result<UnixListener> {
    let lock = File::create(path.with_extension("lock"))?;
    lock.try_lock().map_err(|_| io::Error::new(io::ErrorKind::AddrInUse, "another daemon is using this socket"))?;
    std::mem::forget(lock); // held until this process ends
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn message(kind: u32, values: &[u32]) -> Vec<u8> {
    [kind, values.len() as u32 * 4].iter().chain(values).flat_map(|v| v.to_le_bytes()).collect()
}

impl Page {
    fn new(id: Viewer, to: UnboundedSender<Piece>, waiting: Arc<AtomicUsize>) -> io::Result<Self> {
        Ok(Self { id, to, waiting, compressor: Compressor::new()?, packer: Packer::new(false), known: Known::default(), frames: 0, rounds: 0 })
    }

    /// Sends a chunk that already has its length in front.
    fn send(&mut self, session: &Session, chunk: &[u8]) -> io::Result<()> {
        let start = Instant::now();
        let data = self.compressor.add(chunk)?;
        session.stats.compress_us.fetch_add(start.elapsed().as_micros() as u64, Relaxed);
        session.stats.bytes.fetch_add(data.len() as u64, Relaxed);
        self.waiting.fetch_add(data.len(), Relaxed);
        self.to.send((Instant::now() + session.delay, data)).map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    fn catch_up(&mut self, session: &Session, patient: bool) -> io::Result<usize> {
        let mut known = std::mem::take(&mut self.known);
        let sent = catch_up(&session.mirror, &mut known, &mut |piece| {
            while patient && self.waiting.load(Relaxed) > MOST_WAITING {
                if !session.still(self) {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut chunk = (piece.len() as u32).to_le_bytes().to_vec();
            chunk.extend_from_slice(piece);
            self.send(session, &chunk)
        });
        self.known = known;
        sent
    }

    /// Closes the stream of a page that is no longer the one that plays.
    fn end_replaced(self, session: &Session) {
        let other = session.state.lock().unwrap().viewer.is_some();
        self.end(session, if other { End::TakenOver } else { End::SignedOut });
    }

    /// Tells the page why, and closes its stream.
    fn end(mut self, session: &Session, why: End) {
        let chunk: Vec<u8> = [12, op::END, 4, why as u32].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
        if self.send(session, &chunk).is_ok()
            && let Ok(rest) = self.compressor.finish()
        {
            let _ = self.to.send((Instant::now() + session.delay, rest));
        }
    }
}

impl Session {
    pub fn new(delay: Duration) -> Arc<Self> {
        let (input, queue) = sync_channel(1024);
        let session = Arc::new(Self {
            state: Mutex::default(), changed: Condvar::new(), mirror: Mutex::default(), input, stats: Stats::default(), watched: AtomicBool::new(false), delay,
        });
        let own = session.clone();
        std::thread::spawn(move || own.pass_input(queue));
        session
    }

    /// Follows games, one at a time, for as long as the daemon runs.
    pub fn accept(self: Arc<Self>, listener: UnixListener) {
        std::thread::spawn(move || {
            for game in listener.incoming() {
                match game {
                    Ok(game) => {
                        println!("game connected");
                        // A game that stops reading must not stop us from reading it.
                        let _ = game.set_write_timeout(Some(Duration::from_secs(2)));
                        let game = Arc::new(game);
                        self.state.lock().unwrap().game = Some(game.clone());
                        self.follow(&*game, None);
                        println!("game disconnected");
                    }
                    Err(e) => {
                        eprintln!("accepting the game: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        });
    }

    /// Plays a capture over and over, at the given speed, as if it were a game.
    pub fn replay(self: Arc<Self>, path: PathBuf, speed: f64) {
        std::thread::spawn(move || {
            loop {
                match open_capture(&path) {
                    Ok(source) => self.follow(source, Some(speed)),
                    Err(e) => return eprintln!("{}: {e}", path.display()),
                }
            }
        });
    }

    /// Reads one game's stream to its end.
    fn follow(self: &Arc<Self>, source: impl Read, speed: Option<f64>) {
        self.tell_game(true);
        let mut live = None;
        if let Err(e) = self.pump(source, speed, &mut live) {
            eprintln!("stream: {e}");
        }
        // Before the pages go: one that comes back at once must find nothing of this game, whose ids mean other things in the next.
        *self.mirror.lock().unwrap() = Mirror::default();
        let ready = {
            let mut state = self.state.lock().unwrap();
            if let Some(game) = state.game.take() {
                let _ = game.shutdown(std::net::Shutdown::Both);
            }
            state.viewer = None;
            state.ready.take()
        };
        for page in live.into_iter().chain(ready) {
            page.end(self, End::GameOver);
        }
        self.watched.store(false, Relaxed);
    }

    fn pump(self: &Arc<Self>, mut source: impl Read, speed: Option<f64>, live: &mut Option<Page>) -> io::Result<()> {
        let mut reader = Reader::default();
        let (mut chunk, mut packed, mut due) = (Vec::new(), Vec::new(), Instant::now());
        while read_chunk(&mut source, &mut chunk)? {
            let mut list = Vec::new();
            records(&chunk, &mut list)?;
            let prepared = reader.read(&list)?;
            self.mirror.lock().unwrap().apply(&list, &prepared.pipelines)?;
            let frame = list.iter().rfind(|r| r.op == op::FRAME_STATS);
            if let Some(page) = live.take() {
                *live = self.pass_on(page, &chunk, &list, &prepared, &mut packed, frame.is_some())?;
            }
            let Some(frame) = frame else { continue };
            self.stats.frames.fetch_add(1, Relaxed);
            if live.is_none() {
                *live = self.join()?;
            }
            if let Some(speed) = speed {
                let took = Duration::from_micros(frame.u32(4)? as u64).min(Duration::from_millis(100));
                due = (due + took.div_f64(speed)).max(Instant::now() - Duration::from_millis(50));
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        }
        Ok(())
    }

    /// Sends a chunk to the page that follows the stream. Returns the page if it still does.
    fn pass_on(self: &Arc<Self>, mut page: Page, chunk: &[u8], list: &[Record], prepared: &Prepared, packed: &mut Vec<u8>, frame: bool) -> io::Result<Option<Page>> {
        if self.state.lock().unwrap().viewer != Some(page.id) {
            page.end_replaced(self);
            self.tell_game(true);
            return Ok(None);
        }
        let start = Instant::now();
        packed.clear();
        page.packer.pack(chunk, list, prepared, packed)?;
        self.stats.encode_us.fetch_add(start.elapsed().as_micros() as u64, Relaxed);
        if page.send(self, packed).is_err() {
            self.leave(page.id);
            return Ok(None);
        }
        if !frame {
            return Ok(Some(page));
        }
        page.frames += 1;
        let (mut state, patience) = (self.state.lock().unwrap(), Instant::now() + PATIENCE);
        let own = state.viewer == Some(page.id);
        if let (Some(pace), true) = (&mut state.pace, own) {
            pace.sent(page.frames, Instant::now());
        }
        while state.pace.as_ref().is_some_and(Pace::full) && state.viewer == Some(page.id) && !page.to.is_closed() {
            let left = patience.saturating_duration_since(Instant::now());
            if left.is_zero() {
                drop(state);
                page.known.all_of(&self.mirror.lock().unwrap());
                self.tell_game(true);
                self.clone().bring_up(page);
                return Ok(None);
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        Ok(Some(page))
    }

    /// Between two frames: gives a page that is ready the rest, after which it can follow the stream.
    fn join(&self) -> io::Result<Option<Page>> {
        let ready = self.state.lock().unwrap().ready.take();
        let Some(mut page) = ready else { return Ok(None) };
        if !self.still(&page) {
            self.leave(page.id);
            page.end_replaced(self);
            return Ok(None);
        }
        if page.catch_up(self, false).is_err() {
            self.leave(page.id);
            return Ok(None);
        }
        self.tell_game(false);
        Ok(Some(page))
    }

    /// Whether a page is still the one that plays, and still there.
    fn still(&self, page: &Page) -> bool {
        self.state.lock().unwrap().viewer == Some(page.id) && !page.to.is_closed()
    }

    /// Ends a page's stream and input because its login is no longer valid.
    pub fn dismiss(&self, viewer: Viewer) {
        let (ended, ready) = {
            let mut state = self.state.lock().unwrap();
            (state.viewer.take_if(|v| *v == viewer).is_some(), state.ready.take_if(|p| p.id == viewer))
        };
        if ended {
            self.changed.notify_all();
            self.tell_game(true);
        }
        if let Some(page) = ready {
            page.end(self, End::SignedOut);
        }
    }

    pub fn is_current(&self, viewer: Viewer) -> bool {
        self.state.lock().unwrap().viewer == Some(viewer)
    }

    fn leave(&self, viewer: Viewer) {
        let left = self.state.lock().unwrap().viewer.take_if(|v| *v == viewer).is_some();
        if left {
            self.tell_game(true);
        }
    }

    /// Makes a page the one that plays, in place of any other. `waiting` counts the bytes that `to` holds. A page that comes
    /// back by itself names what it was before in `after`, and does not take the game from one that was opened since.
    pub fn watch(self: Arc<Self>, viewer: Viewer, after: Option<Viewer>, to: UnboundedSender<Piece>, waiting: Arc<AtomicUsize>) -> io::Result<()> {
        let page = Page::new(viewer, to, waiting)?;
        let replaced = {
            let mut state = self.state.lock().unwrap();
            if after.is_some() && state.viewer.is_some() && state.viewer != after {
                drop(state);
                page.end(&self, End::TakenOver);
                return Ok(());
            }
            state.viewer = Some(viewer);
            (state.pace, state.synced) = (Some(Pace::new(Instant::now())), 0);
            state.ready.take()
        };
        self.changed.notify_all();
        if let Some(old) = replaced {
            old.end(&self, End::TakenOver);
        }
        self.tell_game(true); // the old page's keys
        self.bring_up(page);
        Ok(())
    }

    /// Gives a page what it lacks, on a thread of its own, until it is ready to follow the stream.
    fn bring_up(self: Arc<Self>, mut page: Page) {
        std::thread::spawn(move || {
            let start = Instant::now();
            for round in 1.. {
                let Ok(sent) = page.catch_up(&self, true) else { break };
                page.rounds += 1;
                let sync: Vec<u8> = [12, op::SYNC, 4, page.rounds].iter().flat_map(|v: &u32| v.to_le_bytes()).collect();
                if page.send(&self, &sync).is_err() || !self.wait_for_round(&page) {
                    break;
                }
                if sent < SMALL || round == MOST_ROUNDS {
                    let size = self.mirror.lock().unwrap().size();
                    println!("page ready after {round} rounds, {:.1} s; remembering {} MB of buffers and {} operations with {} MB",
                        start.elapsed().as_secs_f32(), size.buffers >> 20, size.operations, size.journal >> 20);
                    let mut state = self.state.lock().unwrap();
                    if state.viewer == Some(page.id) {
                        state.ready = Some(page);
                        return;
                    }
                    break;
                }
            }
            let taken = self.state.lock().unwrap().viewer.is_some_and(|v| v != page.id);
            if taken {
                page.end(&self, End::TakenOver);
            } else {
                self.leave(page.id);
            }
        });
    }

    fn wait_for_round(&self, page: &Page) -> bool {
        let (mut state, limit) = (self.state.lock().unwrap(), Instant::now() + LOST);
        while state.viewer == Some(page.id) && !page.to.is_closed() && Instant::now() < limit {
            if state.synced >= page.rounds {
                return true;
            }
            state = self.changed.wait_timeout(state, Duration::from_millis(200)).unwrap().0;
        }
        false
    }

    /// Without a page the game draws little and holds no keys.
    fn tell_game(&self, detached: bool) {
        self.watched.store(!detached, Relaxed);
        let mut bytes = message(DETACHED, &[detached as u32]);
        if detached {
            bytes.extend(message(RELEASE_ALL, &[]));
        }
        let _ = self.input.send(Message { from: None, due: Instant::now(), bytes });
    }

    /// Takes a message from the page: {u32 frames drawn, u32 last round, input for the game}. False when it makes no sense.
    pub fn receive(&self, viewer: Viewer, message: Vec<u8>) -> bool {
        whole_input(message.get(8..)) && self.input.try_send(Message { from: Some(viewer), due: Instant::now() + self.delay, bytes: message }).is_ok()
    }

    /// Runs on its own thread, because the game may be slow to read and the delay has to pass.
    fn pass_input(&self, queue: Receiver<Message>) {
        for Message { from, due, bytes } in queue {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            let mut state = self.state.lock().unwrap();
            let mut input = &bytes[..];
            if from.is_some() {
                if state.viewer != from {
                    continue; // a page that was replaced, or whose stream is over
                }
                let head: [u32; 2] = [0, 4].map(|at| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
                state.synced = head[1];
                if let Some(pace) = &mut state.pace {
                    pace.drawn(head[0], Instant::now());
                }
                input = &bytes[8..];
            }
            let game = state.game.clone();
            drop(state);
            self.changed.notify_all();
            if let (Some(game), false) = (game, input.is_empty()) {
                let _ = (&*game).write_all(input); // a game that is gone also ends the stream, which reports it
            }
        }
    }
}

/// Whether input is made of whole {u32 type, u32 bytes, payload} messages, and only of kinds a page may send. Anything
/// else would garble all input after it.
fn whole_input(input: Option<&[u8]>) -> bool {
    let Some(mut rest) = input else { return false };
    while !rest.is_empty() {
        let word = |at: usize| Some(u32::from_le_bytes(rest.get(at..at + 4)?.try_into().unwrap()));
        let (Some(1..=RELEASE_ALL), Some(length)) = (word(0), word(4)) else { return false };
        let Some(after) = rest.get(8 + length as usize..) else { return false };
        rest = after;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_whole_messages_that_a_page_may_send() {
        let message = [[3u32, 8, 1, 2], [6, 0, 6, 0]].concat().iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>();
        assert!(whole_input(Some(&message)));
        assert!(whole_input(Some(&[])));
        assert!(!whole_input(None));
        assert!(!whole_input(Some(&message[..15])));
        assert!(!whole_input(Some(&message[..18])));
        assert!(!whole_input(Some(&[1, 0, 0, 0, 255, 255, 255, 255])));
        assert!(!whole_input(Some(&super::message(DETACHED, &[1]))));
    }
}
