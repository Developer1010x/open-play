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
    } = handshake;
    let mut proof = Proof::NotAsked;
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
            _ = tokio::time::sleep(std::time::Duration::from_millis(200)) => continue,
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
            } => return Ok(Admission::NotNow(describe_rejection(&RejectReason::Busy))),
            SignalingMessage::SessionReject { reason } => {
                // The secret is useless now. Next cast will ask for a code.
                if let (RejectReason::NotPaired, Some(store)) = (&reason, store) {
                    if let Err(e) = store.forget(fingerprint) {
                        warn!(%e, "Could not forget the old pairing");
                    }
                }
                return Err(anyhow::anyhow!("{}", describe_rejection(&reason)));
            }
            other => {
                debug!(msg = ?std::mem::discriminant(&other), "Ignoring pre-session message");
            }
        }
    }
}

/// Converts a rejection into a message for the user.
fn describe_rejection(reason: &RejectReason) -> String {
    match reason {
        // The receiver answers `Busy` for several causes and does not say which:
        // another device has the screen or the prompt, or this one was refused a
        // moment ago and has to wait. So the text names both.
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
            "The old pairing did not match. Cast again and type the new code".to_string()
        }
        RejectReason::Denied => "The person at the receiver declined the cast".to_string(),
        RejectReason::WrongCode => "Wrong code. Cast again to get a new one".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Gives `replies` to the handshake of a sender which has no secret.
    async fn admission_for(replies: Vec<SignalingMessage>) -> anyhow::Result<Admission> {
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
        };
        wait_for_session_accept(&outgoing, &mut rx, handshake).await
    }

    /// Reconnect must not become a way to keep troubling someone who said no.
    #[tokio::test]
    async fn a_denied_sender_is_not_allowed_to_retry() {
        for reason in [
            RejectReason::Denied,
            RejectReason::VersionMismatch,
            RejectReason::WrongCode,
        ] {
            let reply = SignalingMessage::SessionReject { reason };
            assert!(admission_for(vec![reply]).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_busy_receiver_or_dropped_link_may_be_retried() {
        let busy = SignalingMessage::SessionReject {
            reason: RejectReason::Busy,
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
        };
        let Ok(Admission::NotNow(text)) = admission_for(vec![busy]).await else {
            panic!("Busy is a temporary refusal");
        };
        assert!(!text.contains("already showing"), "{text}");
        assert!(text.contains("another device"), "{text}");
        assert!(text.contains("wait after a refused try"), "{text}");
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
