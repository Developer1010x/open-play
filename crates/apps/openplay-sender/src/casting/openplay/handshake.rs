//! The wait for Allow, and the proof by a typed code or a remembered secret.
//!
//! Security-relevant: a receiver is believed only after it has proved the code
//! or the remembered secret.

use super::*;

/// Receiver's reply to a session request, when it is not a refusal.
#[derive(Debug)]
pub(super) enum Admission {
    Accepted {
        /// The receiver said it can carry data channels.
        data_channels: bool,
        /// The receiver's screen in pixels, and the most kbps it has a use for,
        /// if it said its screen (older ones send a fixed number nobody chose).
        screen: Option<((u32, u32), u32)>,
    },
    /// Not let in for a temporary reason: receiver is busy (it is busy for a short
    /// while with the session we just lost) or the link dropped.
    NotNow(String),
}

/// Things needed to prove ourselves and to check the receiver also.
pub(super) struct Handshake<'a> {
    pub(super) fingerprint: &'a str,
    /// Secret remembered from an earlier cast to this receiver.
    pub(super) secret: Option<String>,
    /// Where to remember this receiver. `None` remembers nothing.
    pub(super) store: Option<&'a PairedStore>,
    pub(super) control: &'a CastControl,
    pub(super) status: &'a mpsc::UnboundedSender<&'static str>,
    /// The request was for files only, so a refusal is worded for that.
    pub(super) files_only: bool,
}

/// Progress of the handshake.
enum Proof {
    NotAsked,
    CodeWanted {
        challenge: String,
    },
    CodeSent {
        key: SessionKey,
    },
    SecretSent {
        receiver_nonce: String,
        nonce: String,
    },
    /// Receiver has proved itself. Accept is believed only after this.
    Verified,
}

/// How often Stop and the typed code are looked at while the receiver is
/// quiet, and how long it must be quiet before the person is told to press
/// Allow there. Nothing is given up or accepted when it passes.
const QUIET: std::time::Duration = std::time::Duration::from_millis(200);

/// Runs the approval till the receiver accepts or the user gives up.
///
/// A "no" from the person at the receiver, or a wrong code, is an error and not
/// [`Admission::NotNow`]. So a reconnect never asks again after that.
///
/// A `SessionAccept` from a receiver which has not proved the code is refused.
/// Otherwise a fake receiver could just accept and get the screen.
pub(super) async fn wait_for_session_accept(
    outgoing: &mpsc::Sender<SignalingMessage>,
    incoming: &mut mpsc::Receiver<SignalingMessage>,
    handshake: Handshake<'_>,
) -> anyhow::Result<Admission> {
    let Handshake {
        fingerprint,
        secret,
        store,
        control,
        status,
        files_only,
    } = handshake;
    let mut proof = Proof::NotAsked;
    // The receiver sends nothing while its prompt is up, and nothing that
    // says the prompt is up. So "Waiting for Allow" is said once it has been
    // quiet for one look ([`QUIET`]): a refusal that needs no person (busy, a
    // wait after a refused try, files it cannot take) comes sooner than that
    // on a local network, and is then not told after a line about Allow.
    let mut told_waiting = false;
    let closed = || {
        Ok(Admission::NotNow(
            "Receiver closed the connection".to_string(),
        ))
    };

    loop {
        if control.is_stopped() {
            return Err(anyhow::anyhow!("Casting stopped by user"));
        }

        if let Proof::CodeWanted { challenge } = &proof {
            if let Some(code) = control.take_code() {
                let (exchange, message) = CodeExchange::start(Side::Sender, &code, fingerprint);
                let key = exchange.finish(challenge)?;
                let answer = SignalingMessage::PairingResponse {
                    sender_pub_ecdh: message,
                    pin_proof: key.proof(Side::Sender),
                };
                if outgoing.send(answer).await.is_err() {
                    return closed();
                }
                let _ = status.send(STATUS_CHECKING_CODE);
                proof = Proof::CodeSent { key };
            }
        }

        let message = tokio::select! {
            message = incoming.recv() => match message {
                Some(message) => message,
                None => return closed(),
            },
            // Receiver is silent while its prompt is up, so Stop and the typed code
            // have to be checked on a timer also.
            _ = tokio::time::sleep(QUIET) => {
                if !told_waiting && matches!(proof, Proof::NotAsked) {
                    told_waiting = true;
                    let _ = status.send(STATUS_AWAITING_CONSENT);
                }
                continue;
            }
        };

        match message {
            SignalingMessage::PairingChallenge { receiver_pub_ecdh } => {
                control.request_code();
                let _ = status.send(STATUS_ENTER_CODE);
                proof = Proof::CodeWanted {
                    challenge: receiver_pub_ecdh,
                };
            }
            SignalingMessage::PairingConfirm { confirm, .. } => {
                let Proof::CodeSent { key } = &proof else {
                    anyhow::bail!("The receiver confirmed a code which was never sent");
                };
                if !key.verify(Side::Receiver, &confirm) {
                    anyhow::bail!("The receiver could not prove it knows the code");
                }
                if let Some(store) = store {
                    if let Err(e) = store.remember(fingerprint, &key.remembered_secret()) {
                        warn!(%e, "Could not remember this receiver");
                    }
                }
                proof = Proof::Verified;
            }
            SignalingMessage::AuthChallenge { nonce } => {
                let Some(secret) = &secret else {
                    anyhow::bail!("The receiver expects a pairing which this device does not have");
                };
                let mine = pairing::random_hex();
                let answer = SignalingMessage::AuthResponse {
                    proof: pairing::auth_proof(secret, Side::Sender, &nonce, &mine, fingerprint),
                    nonce: mine.clone(),
                };
                if outgoing.send(answer).await.is_err() {
                    return closed();
                }
                proof = Proof::SecretSent {
                    receiver_nonce: nonce,
                    nonce: mine,
                };
            }
            SignalingMessage::AuthConfirm { proof: theirs } => {
                let (
                    Proof::SecretSent {
                        receiver_nonce,
                        nonce,
                    },
                    Some(secret),
                ) = (&proof, &secret)
                else {
                    anyhow::bail!("The receiver confirmed a pairing which was never offered");
                };
                if !pairing::verify_auth_proof(
                    secret,
                    Side::Receiver,
                    receiver_nonce,
                    nonce,
                    fingerprint,
                    &theirs,
                ) {
                    anyhow::bail!("This is not the receiver paired with earlier");
                }
                proof = Proof::Verified;
            }
            SignalingMessage::SessionAccept {
                receiver_id,
                negotiated,
                data_channels,
            } => {
                if !matches!(proof, Proof::Verified) {
                    anyhow::bail!(
                        "The receiver accepted without checking the code, so not casting"
                    );
                }
                info!(%receiver_id, codec = %negotiated.video_codec, "Session accepted");
                return Ok(Admission::Accepted {
                    data_channels,
                    screen: negotiated
                        .screen
                        .map(|s| ((s.width, s.height), negotiated.max_bitrate_kbps)),
                });
            }
            SignalingMessage::SessionReject {
                reason: RejectReason::Busy,
                wait_secs,
            } => {
                let text = match wait_secs {
                    // No wait of 0 s: that is no wait, and the old words fit.
                    Some(secs) if secs > 0 => describe_wait(secs, files_only),
                    _ => describe_rejection(&RejectReason::Busy, files_only),
                };
                return Ok(Admission::NotNow(text));
            }
            SignalingMessage::SessionReject { reason, .. } => {
                // The secret is useless now. Next cast will ask for a code.
                if let (RejectReason::NotPaired, Some(store)) = (&reason, store) {
                    if let Err(e) = store.forget(fingerprint) {
                        warn!(%e, "Could not forget the old pairing");
                    }
                }
                return Err(anyhow::anyhow!(
                    "{}",
                    describe_rejection(&reason, files_only)
                ));
            }
            other => {
                debug!(msg = ?std::mem::discriminant(&other), "Ignoring pre-session message");
            }
        }
    }
}

/// The words before the seconds in [`describe_wait`], by which [`told_wait`]
/// finds them again.
const WAIT_BEFORE: &str = "The receiver asks you to wait ";

/// The message for a receiver that makes this device wait after a refused try,
/// and says for how long. The number is the receiver's, so it is cut to the
/// longest wait a receiver gives: it is only ever shown, never acted on.
fn describe_wait(secs: u32, files_only: bool) -> String {
    let secs = secs.min(MAX_WAIT_SECS);
    let unit = if secs == 1 { "second" } else { "seconds" };
    let again = if files_only {
        "Then send the files again"
    } else {
        "Then cast again"
    };
    format!("{WAIT_BEFORE}{secs} {unit} after a refused try. {again}")
}

/// The seconds a text of [`describe_wait`] names, for the window, which puts
/// them in words of its own.
pub(crate) fn told_wait(raw: &str) -> Option<u32> {
    let after = &raw[raw.find(WAIT_BEFORE)? + WAIT_BEFORE.len()..];
    let digits = after.split(' ').next()?;
    let secs: u32 = digits.parse().ok()?;
    Some(secs.clamp(1, MAX_WAIT_SECS))
}

/// Converts a rejection into a message for the user. `files_only` is whether
/// the request was for Quick Send without a cast.
fn describe_rejection(reason: &RejectReason, files_only: bool) -> String {
    // What to do next, where the text says it.
    let again = if files_only {
        "Send the files again"
    } else {
        "Cast again"
    };
    match reason {
        RejectReason::Busy if files_only => "The receiver cannot take files right now. \
             It may be busy with another device, \
             or making you wait after a refused try. \
             Wait a little and send them again"
            .to_string(),
        // A files-only request names no codec. A receiver from before such
        // requests sees only that, and one without data channels answers the
        // same way: neither can take files on their own.
        RejectReason::NoCompatibleCodecs if files_only => {
            "This receiver cannot take files without a cast. Cast to it first and send them \
             during the cast, or update OpenPlay there if it is a computer"
                .to_string()
        }
        RejectReason::Denied if files_only => {
            "The person at the receiver declined the files".to_string()
        }
        // The receiver answers `Busy` for several causes: another device has the
        // screen or the prompt, or this one was refused a moment ago and has to
        // wait. A newer receiver gives the seconds with the wait
        // ([`describe_wait`]); an older one gives nothing in either case, so with
        // no seconds the text still names both.
        RejectReason::Busy => "The receiver cannot take this cast right now. \
             It may be busy with another device, \
             or making you wait after a refused try. \
             Wait a little and cast again"
            .to_string(),
        RejectReason::VersionMismatch => {
            "Receiver runs a different OpenPlay version — update both ends".to_string()
        }
        RejectReason::NoCompatibleCodecs => "Receiver does not support H.264".to_string(),
        RejectReason::NotPaired => {
            format!("The old pairing did not match. {again} and type the new code")
        }
        RejectReason::Denied => "The person at the receiver declined the cast".to_string(),
        RejectReason::WrongCode => format!("Wrong code. {again} to get a new one"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives `replies` to the handshake of a sender which has no secret.
    async fn admission(
        replies: Vec<SignalingMessage>,
        files_only: bool,
    ) -> anyhow::Result<Admission> {
        let (tx, mut rx) = mpsc::channel(4);
        for reply in replies {
            tx.send(reply).await.expect("queue the reply");
        }
        drop(tx);
        let (outgoing, _sent) = mpsc::channel(4);
        let (status, _status_rx) = mpsc::unbounded_channel();
        let dir = tempfile::tempdir().unwrap();
        let handshake = Handshake {
            fingerprint: "aabb",
            secret: None,
            store: Some(&PairedStore::new(dir.path().join("paired.json"))),
            control: &CastControl::new(None),
            status: &status,
            files_only,
        };
        wait_for_session_accept(&outgoing, &mut rx, handshake).await
    }

    /// A refusal that comes at once is not told after "Waiting for Allow":
    /// nobody was asked. A receiver that stays quiet is waiting for a
    /// person, and only then is the line about Allow shown, once.
    #[tokio::test]
    async fn waiting_for_allow_is_said_only_once_the_receiver_is_quiet() {
        async fn statuses(reply: Option<SignalingMessage>, files_only: bool) -> Vec<&'static str> {
            let (tx, mut rx) = mpsc::channel(4);
            let (outgoing, _sent) = mpsc::channel(4);
            let (status, mut told) = mpsc::unbounded_channel();
            let control = CastControl::new(None);
            let handshake = Handshake {
                fingerprint: "aabb",
                secret: None,
                store: None,
                control: &control,
                status: &status,
                files_only,
            };
            match reply {
                Some(reply) => {
                    tx.send(reply).await.expect("queue the reply");
                    let _ = wait_for_session_accept(&outgoing, &mut rx, handshake).await;
                }
                // Quiet for three looks, as a receiver with its prompt up.
                None => {
                    let quiet = wait_for_session_accept(&outgoing, &mut rx, handshake);
                    assert!(tokio::time::timeout(QUIET * 3 + QUIET / 2, quiet)
                        .await
                        .is_err());
                }
            }
            drop(status);
            let mut all = Vec::new();
            while let Some(line) = told.recv().await {
                all.push(line);
            }
            all
        }
        let refusal = |reason, wait_secs| SignalingMessage::SessionReject { reason, wait_secs };

        // The wait after a refused try, and a receiver that takes no files alone.
        let busy = statuses(Some(refusal(RejectReason::Busy, Some(20))), false).await;
        assert!(busy.is_empty(), "{busy:?}");
        let no_files = refusal(RejectReason::NoCompatibleCodecs, None);
        let no_files = statuses(Some(no_files), true).await;
        assert!(no_files.is_empty(), "{no_files:?}");

        let quiet = statuses(None, false).await;
        assert_eq!(quiet, [STATUS_AWAITING_CONSENT]);
    }

    async fn admission_for(replies: Vec<SignalingMessage>) -> anyhow::Result<Admission> {
        admission(replies, false).await
    }

    /// An older receiver, or one without data channels, refuses a files-only
    /// request for its missing codec. The person must not read about H.264.
    #[tokio::test]
    async fn a_files_only_refusal_is_about_files_and_not_about_the_picture() {
        let no_codecs = || {
            vec![SignalingMessage::SessionReject {
                reason: RejectReason::NoCompatibleCodecs,
                wait_secs: None,
            }]
        };
        let text = admission(no_codecs(), true)
            .await
            .expect_err("a refusal is final")
            .to_string();
        assert!(text.contains("cannot take files without a cast"), "{text}");
        // What to do, for a tablet (which never takes files alone) and for a
        // computer with an older OpenPlay.
        assert!(text.contains("Cast to it first"), "{text}");
        assert!(
            text.contains("update OpenPlay there if it is a computer"),
            "{text}"
        );
        assert!(!text.contains("H.264"), "{text}");

        // A cast is told what it was told before.
        let text = admission(no_codecs(), false)
            .await
            .expect_err("a refusal is final")
            .to_string();
        assert_eq!(text, "Receiver does not support H.264");

        let denied = vec![SignalingMessage::SessionReject {
            reason: RejectReason::Denied,
            wait_secs: None,
        }];
        let text = admission(denied, true).await.unwrap_err().to_string();
        assert!(!text.contains("cast"), "{text}");

        // Nothing a files-only sender is told is about casting.
        for reason in [
            RejectReason::Busy,
            RejectReason::NotPaired,
            RejectReason::WrongCode,
        ] {
            let text = describe_rejection(&reason, true);
            assert!(!text.to_lowercase().contains("cast"), "{text}");
        }
        assert_eq!(
            describe_rejection(&RejectReason::WrongCode, false),
            "Wrong code. Cast again to get a new one"
        );
    }

    /// Reconnect must not become a way to keep troubling someone who said no.
    #[tokio::test]
    async fn a_denied_sender_is_not_allowed_to_retry() {
        for reason in [
            RejectReason::Denied,
            RejectReason::VersionMismatch,
            RejectReason::WrongCode,
        ] {
            // A wait with another reason changes nothing: it is still a "no".
            for wait_secs in [None, Some(40)] {
                let reply = SignalingMessage::SessionReject {
                    reason: reason.clone(),
                    wait_secs,
                };
                assert!(admission_for(vec![reply]).await.is_err());
            }
        }
    }

    #[tokio::test]
    async fn a_busy_receiver_or_dropped_link_may_be_retried() {
        let busy = SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: None,
        };
        for replies in [vec![busy], vec![]] {
            assert!(matches!(
                admission_for(replies).await,
                Ok(Admission::NotNow(_))
            ));
        }
    }

    /// The receiver also answers `Busy` while it makes a refused sender wait, for
    /// example after a wrong code. The text must be true in that case too.
    #[tokio::test]
    async fn the_busy_text_also_covers_the_wait_after_a_refusal() {
        let busy = SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs: None,
        };
        let Ok(Admission::NotNow(text)) = admission_for(vec![busy]).await else {
            panic!("Busy is a temporary refusal");
        };
        assert!(!text.contains("already showing"), "{text}");
        assert!(text.contains("another device"), "{text}");
        assert!(text.contains("wait after a refused try"), "{text}");
    }

    async fn busy_text(wait_secs: Option<u32>, files_only: bool) -> String {
        let busy = SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
            wait_secs,
        };
        match admission(vec![busy], files_only).await {
            Ok(Admission::NotNow(text)) => text,
            other => panic!("Busy is a temporary refusal, got {other:?}"),
        }
    }

    /// A receiver that says how long the wait is has its number shown, and the
    /// guess about another device is left out: this receiver has said why.
    #[tokio::test]
    async fn a_told_wait_is_shown_in_seconds() {
        let text = busy_text(Some(40), false).await;
        assert_eq!(
            text,
            "The receiver asks you to wait 40 seconds after a refused try. Then cast again"
        );
        assert_eq!(told_wait(&text), Some(40));
        assert_eq!(
            busy_text(Some(1), false).await,
            "The receiver asks you to wait 1 second after a refused try. Then cast again"
        );
        assert_eq!(
            busy_text(Some(40), true).await,
            "The receiver asks you to wait 40 seconds after a refused try. \
             Then send the files again"
        );
    }

    /// The number is the receiver's own. One that no receiver gives is cut to
    /// the longest real wait, so a hostile receiver cannot show a wait of years.
    #[tokio::test]
    async fn a_told_wait_is_cut_to_the_longest_real_one() {
        assert_eq!(MAX_WAIT_SECS, 120);
        for secs in [120, 121, 86_400, u32::MAX] {
            let text = busy_text(Some(secs), false).await;
            assert!(text.contains("wait 120 seconds"), "{text}");
            assert_eq!(told_wait(&text), Some(120));
        }
        // Also for a text which did not come through `describe_wait`.
        assert_eq!(
            told_wait("The receiver asks you to wait 4000000000 seconds after"),
            Some(120)
        );
        assert_eq!(
            told_wait("The receiver asks you to wait 99999999999 s"),
            None
        );
        assert_eq!(told_wait("The receiver asks you to wait -5 seconds"), None);
        assert_eq!(told_wait("Wait a little and cast again"), None);
    }

    /// A wait of 0 s, or none (an older receiver, or one busy with another
    /// device), keeps the words that name both causes.
    #[tokio::test]
    async fn no_told_wait_keeps_the_old_words() {
        for wait_secs in [None, Some(0)] {
            let text = busy_text(wait_secs, false).await;
            assert!(text.contains("another device"), "{text}");
            assert!(text.contains("wait after a refused try"), "{text}");
            assert_eq!(told_wait(&text), None);
        }
    }

    /// A fake receiver which skips the code must not get the screen.
    #[tokio::test]
    async fn an_accept_without_proof_is_refused() {
        let accept = SignalingMessage::SessionAccept {
            receiver_id: "impostor".to_string(),
            negotiated: openplay_protocol::NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: None,
                max_bitrate_kbps: 1000,
                framerate: 30,
                screen: None,
            },
            data_channels: true,
        };
        assert!(admission_for(vec![accept]).await.is_err());
    }

    fn accept() -> SignalingMessage {
        SignalingMessage::SessionAccept {
            receiver_id: "receiver".to_string(),
            negotiated: openplay_protocol::NegotiatedParams {
                video_codec: "h264".to_string(),
                audio_codec: None,
                max_bitrate_kbps: 1000,
                framerate: 30,
                screen: None,
            },
            data_channels: true,
        }
    }

    /// Full code flow with a receiver which knows the code. Then the next cast
    /// uses only what was remembered from the first.
    #[tokio::test]
    async fn a_typed_code_pairs_and_the_next_cast_needs_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = PairedStore::new(dir.path().join("paired.json"));
        let control = CastControl::new(None);
        let (outgoing, mut sent) = mpsc::channel(4);
        let (replies, mut incoming) = mpsc::channel(4);
        let (status, _status_rx) = mpsc::unbounded_channel();
        let handshake = |secret| Handshake {
            fingerprint: "aabb",
            secret,
            store: Some(&store),
            control: &control,
            status: &status,
            files_only: false,
        };

        let receiver = async {
            let (exchange, message) = CodeExchange::start(Side::Receiver, "123456", "aabb");
            replies
                .send(SignalingMessage::PairingChallenge {
                    receiver_pub_ecdh: message,
                })
                .await
                .unwrap();
            while !control.wants_code() {
                tokio::task::yield_now().await;
            }
            control.submit_code("123456".to_string());

            let Some(SignalingMessage::PairingResponse {
                sender_pub_ecdh,
                pin_proof,
            }) = sent.recv().await
            else {
                panic!("expected the answer to the code");
            };
            let key = exchange.finish(&sender_pub_ecdh).unwrap();
            assert!(key.verify(Side::Sender, &pin_proof));
            replies
                .send(SignalingMessage::PairingConfirm {
                    confirm: key.proof(Side::Receiver),
                    receiver_cert_fingerprint: "aabb".to_string(),
                })
                .await
                .unwrap();
            replies.send(accept()).await.unwrap();
            key.remembered_secret()
        };
        let (admission, secret) = tokio::join!(
            wait_for_session_accept(&outgoing, &mut incoming, handshake(None)),
            receiver
        );
        assert!(matches!(admission, Ok(Admission::Accepted { .. })));
        assert_eq!(store.secret("aabb").as_deref(), Some(secret.as_str()));

        let receiver = async {
            replies
                .send(SignalingMessage::AuthChallenge {
                    nonce: "theirs".to_string(),
                })
                .await
                .unwrap();
            let Some(SignalingMessage::AuthResponse { nonce, proof }) = sent.recv().await else {
                panic!("expected the proof of the secret");
            };
            assert!(pairing::verify_auth_proof(
                &secret,
                Side::Sender,
                "theirs",
                &nonce,
                "aabb",
                &proof
            ));
            let proof = pairing::auth_proof(&secret, Side::Receiver, "theirs", &nonce, "aabb");
            replies
                .send(SignalingMessage::AuthConfirm { proof })
                .await
                .unwrap();
            replies.send(accept()).await.unwrap();
        };
        let (admission, ()) = tokio::join!(
            wait_for_session_accept(&outgoing, &mut incoming, handshake(Some(secret.clone()))),
            receiver
        );
        assert!(matches!(admission, Ok(Admission::Accepted { .. })));
        assert!(!control.wants_code());
    }
}
