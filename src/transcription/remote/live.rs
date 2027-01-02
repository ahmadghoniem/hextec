//! Sends a dictation's sound to the server while it is being spoken, so the
//! server can read each part as soon as it is complete and only the last one
//! is left at the stop.
//!
//! Under the Custom API's base URL (`docs/hextec.md`):
//!
//! - `POST /dictations` starts one and answers `{"id": "..."}`
//! - `POST /dictations/{id}/audio` takes the next 16-bit little-endian samples
//!   (16 kHz, mono)
//! - `POST /dictations/{id}/finish?samples=N` ends it at `N` samples and
//!   answers `{"text": "..."}`
//! - `DELETE /dictations/{id}` drops it
//!
//! The finished clip stays the authority. Whenever this fails, or the server
//! has no such address, the caller sends the whole clip as Hex does.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::transcription::engine::Transcribed;

use super::secrets::CustomSecrets;

/// Sound goes out in blocks of at least this many 16 kHz samples (0.2 s).
const BLOCK: usize = 3_200;
/// How long the server may take to accept a start, a block, or a cancel.
const QUICK: Duration = Duration::from_secs(10);
/// How long it may take to read what is left at the stop.
const FINISH: Duration = Duration::from_secs(300);
/// How often a waiting finish checks whether Hex is quitting.
const POLL: Duration = Duration::from_millis(100);

enum Message {
    Sound(Vec<f32>),
    /// The clip's length in samples, and where its text goes.
    Finish(usize, Sender<Result<String, String>>),
}

/// One dictation on its way to the server. Dropping it before [`finish`]
/// cancels it there.
///
/// [`finish`]: Self::finish
pub(crate) struct LiveSound {
    sender: Sender<Message>,
    sent: usize,
}

impl LiveSound {
    /// Opens a dictation on the server behind `base_url`, in the background.
    pub(super) fn start(base_url: &str, provider_id: &str) -> Option<Self> {
        let base_url = base_url.trim().trim_end_matches('/').to_owned();
        let provider_id = provider_id.to_owned();
        if !crate::app_settings::valid_http_base_url(&base_url) {
            return None;
        }
        Self::spawn(move || {
            let secrets = super::secrets::shared_secrets()?.for_provider(&provider_id);
            Server::new(base_url, &secrets)
        })
    }

    fn spawn(server: impl FnOnce() -> Result<Server, String> + Send + 'static) -> Option<Self> {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("hex-live-sound".into())
            .spawn(move || {
                // Ending drops the receiver, so later sound is not kept and a
                // finish fails at once.
                if let Err(error) = server().and_then(|server| run(&server, &receiver)) {
                    tracing::info!(%error, "the server did not take the sound while it was spoken");
                }
            })
            .map_err(|error| tracing::warn!(%error, "could not start sending sound"))
            .ok()?;
        Some(Self { sender, sent: 0 })
    }

    /// How many of the clip's samples have been handed over.
    pub(crate) fn sent(&self) -> usize {
        self.sent
    }

    /// Takes the recorded samples after [`Self::sent`], once they fill a block.
    pub(crate) fn feed(&mut self, fresh: &[f32]) {
        if fresh.len() >= BLOCK {
            self.push(fresh);
        }
    }

    fn push(&mut self, fresh: &[f32]) {
        self.sent += fresh.len();
        let _ = self.sender.send(Message::Sound(fresh.to_vec()));
    }

    /// Sends the rest of the finished clip and waits for its text. `quitting`
    /// ends the wait.
    pub(crate) fn finish(
        mut self,
        clip: &[f32],
        quitting: impl Fn() -> bool,
    ) -> Result<Transcribed, String> {
        let started = Instant::now();
        // Sound heard after the stop can already be there; the length cuts it.
        let pieces_from = self.sent.min(clip.len());
        if pieces_from < clip.len() {
            self.push(&clip[pieces_from..]);
        }
        let (reply, text) = mpsc::channel();
        let gone = || "the live connection had already ended".to_owned();
        self.sender
            .send(Message::Finish(clip.len(), reply))
            .map_err(|_| gone())?;
        loop {
            match text.recv_timeout(POLL) {
                Ok(text) => return text.map(|text| super::transcribed(started, text)),
                Err(RecvTimeoutError::Disconnected) => return Err(gone()),
                Err(RecvTimeoutError::Timeout) if quitting() => return Err("Hex is quitting".into()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

fn run(server: &Server, receiver: &Receiver<Message>) -> Result<(), String> {
    let id = server.start()?;
    loop {
        let Ok(message) = receiver.recv() else {
            return server.cancel(&id);
        };
        let (mut sound, mut finish) = match message {
            Message::Sound(sound) => (sound, None),
            Message::Finish(samples, reply) => (Vec::new(), Some((samples, reply))),
        };
        // One request carries everything that arrived during the last one.
        while finish.is_none() {
            match receiver.try_recv() {
                Ok(Message::Sound(more)) => sound.extend(more),
                Ok(Message::Finish(samples, reply)) => finish = Some((samples, reply)),
                Err(_) => break,
            }
        }
        if !sound.is_empty()
            && let Err(error) = server.sound(&id, &sound)
        {
            let _ = server.cancel(&id);
            return Err(error);
        }
        if let Some((samples, reply)) = finish {
            let _ = reply.send(server.finish(&id, samples));
            return Ok(());
        }
    }
}

struct Server {
    base_url: String,
    headers: BTreeMap<String, String>,
    quick: ureq::Agent,
    slow: ureq::Agent,
}

impl Server {
    fn new(base_url: String, secrets: &CustomSecrets) -> Result<Self, String> {
        let parsed = url::Url::parse(&base_url).map_err(|_| "the server's address is invalid")?;
        let agent = |limit: Duration| {
            let configure = |config: crate::net::Config| {
                config
                    .https_only(false)
                    .max_redirects(0)
                    .http_status_as_error(false)
                    .timeout_global(Some(limit))
            };
            if super::is_loopback(&parsed) {
                crate::net::loopback_agent(configure)
            } else {
                crate::net::agent(&base_url, configure)
            }
        };
        let (quick, slow) = (agent(QUICK), agent(FINISH));
        let mut headers = secrets.headers.clone();
        if !secrets.api_key.is_empty() {
            headers.insert(
                "Authorization".into(),
                format!("Bearer {}", secrets.api_key),
            );
        }
        Ok(Self {
            base_url,
            headers,
            quick,
            slow,
        })
    }

    fn start(&self) -> Result<String, String> {
        let answer = self.send(&self.quick, "POST", "", Vec::new())?;
        let id = text_field(&answer, "id")?;
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        if id.is_empty() || id.len() > 128 || !id.bytes().all(plain) {
            return Err("the server answered with an unusable dictation id".into());
        }
        Ok(id)
    }

    fn sound(&self, id: &str, samples: &[f32]) -> Result<(), String> {
        self.send(&self.quick, "POST", &format!("/{id}/audio"), pcm16(samples))
            .map(drop)
    }

    fn finish(&self, id: &str, samples: usize) -> Result<String, String> {
        let path = format!("/{id}/finish?samples={samples}");
        text_field(&self.send(&self.slow, "POST", &path, Vec::new())?, "text")
    }

    fn cancel(&self, id: &str) -> Result<(), String> {
        self.send(&self.quick, "DELETE", &format!("/{id}"), Vec::new())
            .map(drop)
    }

    fn send(
        &self,
        agent: &ureq::Agent,
        method: &str,
        path: &str,
        body: Vec<u8>,
    ) -> Result<Vec<u8>, String> {
        let url = format!("{}/dictations{path}", self.base_url);
        let mut request = ureq::http::Request::builder()
            .method(method)
            .uri(&url)
            .header("Content-Type", "application/octet-stream");
        for (name, value) in &self.headers {
            request = request.header(name.as_str(), value.as_str());
        }
        let invalid = |_| "the request to the server is invalid".to_owned();
        let response = if method == "DELETE" {
            agent.run(request.body(()).map_err(invalid)?)
        } else {
            agent.run(request.body(body).map_err(invalid)?)
        };
        let mut response = response.map_err(|error| crate::net::unreachable(&url, &error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!("the server answered HTTP {}", status.as_u16()));
        }
        response
            .body_mut()
            .read_to_vec()
            .map_err(|error| crate::net::unreachable(&url, &error))
    }
}

fn text_field(answer: &[u8], name: &str) -> Result<String, String> {
    serde_json::from_slice::<Value>(answer)
        .ok()
        .and_then(|answer| answer.get(name)?.as_str().map(str::to_owned))
        .ok_or_else(|| format!("the server's answer has no {name}"))
}

/// The same rounding as the whole clip's WAV, so both carry the same sound.
fn pcm16(samples: &[f32]) -> Vec<u8> {
    samples
        .iter()
        .flat_map(|sample| super::pcm16_sample(*sample).to_le_bytes())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// Answers as a server that takes live dictation, or has no such address,
    /// until the dictation ends. Returns each request line and body.
    fn serve(takes_live: bool) -> (String, std::thread::JoinHandle<Vec<(String, Vec<u8>)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let mut seen = Vec::new();
            loop {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let (mut line, mut length) = (String::new(), 0);
                reader.read_line(&mut line).unwrap();
                loop {
                    let mut header = String::new();
                    reader.read_line(&mut header).unwrap();
                    if header.trim().is_empty() {
                        break;
                    }
                    if let Some(value) = header.to_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request = line.trim().trim_end_matches(" HTTP/1.1").to_owned();
                let (status, answer) = match request.as_str() {
                    _ if !takes_live => (404, "{}"),
                    "POST /v1/dictations" => (200, r#"{"id":"a1"}"#),
                    line if line.contains("/finish") => (200, r#"{"text":"hello there"}"#),
                    _ => (200, "{}"),
                };
                let over =
                    !takes_live || request.contains("/finish") || request.starts_with("DELETE");
                seen.push((request, body));
                write!(
                    reader.get_mut(),
                    "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                )
                .unwrap();
                if over {
                    return seen;
                }
            }
        });
        (base, thread)
    }

    fn live(base: String) -> LiveSound {
        LiveSound::spawn(move || Server::new(base, &CustomSecrets::default())).unwrap()
    }

    #[test]
    fn sends_every_sample_once_and_returns_the_text() {
        let (base, server) = serve(true);
        let clip: Vec<f32> = (0..8_000).map(|n| (n as f32 * 0.01).sin() * 0.5).collect();
        let mut live = live(base);
        live.feed(&clip[..100]);
        assert_eq!(live.sent(), 0, "less than a block waits");
        live.feed(&clip[..4_000]);
        assert_eq!(live.sent(), 4_000);
        assert_eq!(live.finish(&clip, || false).unwrap().text, "hello there");
        let seen = server.join().unwrap();
        assert_eq!(seen[0].0, "POST /v1/dictations");
        let (last, sound) = seen[1..].split_last().unwrap();
        assert_eq!(last.0, "POST /v1/dictations/a1/finish?samples=8000");
        assert!(sound.iter().all(|(line, _)| line == "POST /v1/dictations/a1/audio"));
        let sent: Vec<u8> = sound.iter().flat_map(|(_, body)| body.clone()).collect();
        assert_eq!(sent, pcm16(&clip));
    }

    #[test]
    fn sound_past_the_stop_is_cut_by_the_length() {
        let (base, server) = serve(true);
        let mut live = live(base);
        live.feed(&[0.1; 5_000]);
        live.finish(&[0.1; 4_800], || false).unwrap();
        let seen = server.join().unwrap();
        assert!(seen.last().unwrap().0.ends_with("?samples=4800"));
    }

    #[test]
    fn a_server_without_live_dictation_fails_the_finish_at_once() {
        let (base, server) = serve(false);
        let live = live(base);
        server.join().unwrap();
        let started = Instant::now();
        assert!(live.finish(&[0.1; 8_000], || false).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn dropping_it_cancels_the_dictation() {
        let (base, server) = serve(true);
        drop(live(base));
        assert_eq!(server.join().unwrap()[1].0, "DELETE /v1/dictations/a1");
    }
}
