//! `org.openplay.core.airplay.AirPlayNative` native methods. Each one only
//! converts arguments and calls [`crate::facade`]; the rules live there.
//!
//! `with_env` runs the body under `catch_unwind`, so no panic crosses into
//! the JVM. An error or panic becomes a `java.lang.RuntimeException` whose
//! message starts `Rust error: openplay airplay error <n> <NAME>` or
//! `Rust panic:`, and the method returns 0, false or null. No message holds a
//! code, a key or a device name.

use std::fmt;
use std::time::Duration;

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JByteArray, JByteBuffer, JClass, JLongArray};
use jni::sys::{jboolean, jint, jlong};
use jni::EnvUnowned;

use crate::facade::{self, registry, Config, ErrorCode};

#[derive(Debug)]
enum Failure {
    AirPlay(ErrorCode),
    Jni(jni::errors::Error),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::AirPlay(code) => code.fmt(f),
            Failure::Jni(e) => write!(f, "JNI: {e}"),
        }
    }
}

impl std::error::Error for Failure {}

impl From<ErrorCode> for Failure {
    fn from(code: ErrorCode) -> Self {
        Failure::AirPlay(code)
    }
}

impl From<jni::errors::Error> for Failure {
    fn from(e: jni::errors::Error) -> Self {
        Failure::Jni(e)
    }
}

type Result<T> = std::result::Result<T, Failure>;

/// Waits are capped so that a wrong argument cannot park a thread for good.
fn wait(timeout_ms: jint) -> Duration {
    Duration::from_millis(timeout_ms.clamp(0, 5_000) as u64)
}

fn narrow<T: TryFrom<jint>>(v: jint) -> Result<T> {
    Ok(T::try_from(v).map_err(|_| ErrorCode::BadInput)?)
}

/// `AirPlayNative.start`: starts a receiver with these settings and returns its handle.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_start<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    name: JByteArray<'local>,
    port: jint,
    secret: JByteArray<'local>,
    remembered: JByteArray<'local>,
    width: jint,
    height: jint,
    max_fps: jint,
    max_hold_ms: jint,
    trace: jboolean,
) -> jlong {
    env.with_env(|env| -> Result<_> {
        let name =
            String::from_utf8(env.convert_byte_array(&name)?).map_err(|_| ErrorCode::BadInput)?;
        let secret = env.convert_byte_array(&secret)?;
        let secret = match secret.len() {
            0 => None,
            32 => Some(<[u8; 32]>::try_from(&secret[..]).map_err(|_| ErrorCode::BadInput)?),
            _ => return Err(ErrorCode::BadInput.into()),
        };
        let remembered = String::from_utf8(env.convert_byte_array(&remembered)?)
            .map_err(|_| ErrorCode::BadInput)?;
        Ok(registry().start(Config {
            name,
            port: narrow(port)?,
            secret,
            remembered: facade::parse_remembered(&remembered)?,
            width: narrow(width)?,
            height: narrow(height)?,
            max_fps: narrow(max_fps)?,
            max_hold_ms: narrow(max_hold_ms)?,
            advertise: true,
            trace,
        })?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.stop`: stops the receiver behind `handle`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_stop<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    env.with_env(|_| -> Result<_> { Ok(registry().stop(handle)?) })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.port`: the control port the receiver is bound to.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_port<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> jint {
    env.with_env(|_| -> Result<_> { Ok(jint::from(registry().port(handle)?)) })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.identitySecret`: the 32-byte identity for the app to store and pass back to `start`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_identitySecret<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    env.with_env(|env| -> Result<_> {
        let secret = registry().identity_secret(handle)?;
        Ok(env.byte_array_from_slice(&secret)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// The next event as one UTF-8 line (`facade::Event::line`); empty: none yet.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_nextEvent<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    timeout_ms: jint,
) -> JByteArray<'local> {
    env.with_env(|env| -> Result<_> {
        let line = registry()
            .next_event(handle, wait(timeout_ms))?
            .map(|e| e.line())
            .unwrap_or_default();
        Ok(env.byte_array_from_slice(line.as_bytes())?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.decide`: passes on the person's answer to the prompt with this `ticket`; false if that prompt is gone.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_decide<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    ticket: jlong,
    allow: jboolean,
) -> jboolean {
    env.with_env(|_| -> Result<_> {
        let ticket = u64::try_from(ticket).map_err(|_| ErrorCode::BadInput)?;
        Ok(registry().decide(handle, ticket, allow)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// Copies the next frame into `buffer` (a direct `ByteBuffer`, such as a
/// `MediaCodec` input buffer), from its start. Returns the length, or 0 for
/// none yet. `meta[0]`: the sender's time in nanoseconds; `meta[1]`: 1 for a
/// keyframe.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_nextFrame<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    buffer: JByteBuffer<'local>,
    meta: JLongArray<'local>,
    timeout_ms: jint,
) -> jint {
    env.with_env(|env| -> Result<_> {
        let address = env.get_direct_buffer_address(&buffer)?;
        let capacity = env.get_direct_buffer_capacity(&buffer)?;
        if address.is_null() {
            return Err(ErrorCode::BadInput.into());
        }
        // Safety: the JVM says `address` is the start of `capacity` bytes of
        // a direct buffer, and `buffer` (a local reference) keeps it alive
        // for this call. The app does not touch the buffer during the call:
        // it is an input buffer the codec has handed to this thread.
        let out = unsafe { std::slice::from_raw_parts_mut(address, capacity) };
        let Some(frame) = registry().next_frame(handle, out, wait(timeout_ms))? else {
            return Ok(0);
        };
        let sender = i64::try_from(frame.sender_ns).unwrap_or(0);
        meta.set_region(env, 0, &[sender, i64::from(frame.keyframe)])?;
        Ok(jint::try_from(frame.len).map_err(|_| ErrorCode::FrameTooLarge)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.releaseAt`: when to show a frame stamped `sender_ns`, on the clock of `now_ns`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_releaseAt<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    sender_ns: jlong,
    now_ns: jlong,
) -> jlong {
    env.with_env(|_| -> Result<_> {
        let sender = u64::try_from(sender_ns).unwrap_or(0);
        let now = u64::try_from(now_ns).map_err(|_| ErrorCode::BadInput)?;
        let at = registry().release_at(handle, sender, now)?;
        Ok(jlong::try_from(at).unwrap_or(now_ns))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// `AirPlayNative.decoderReset`: the decoder failed or was replaced, so start again from a keyframe.
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_decoderReset<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    env.with_env(|_| -> Result<_> { Ok(registry().decoder_reset(handle)?) })
        .resolve::<ThrowRuntimeExAndDefault>()
}

/// Frames a second, bits a second, jitter (us), late, dropped, hold (us).
#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_airplay_AirPlayNative_stats<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JLongArray<'local> {
    env.with_env(|env| -> Result<_> {
        let (p, hold_ns) = registry().stats(handle)?;
        let clip = |v: u64| i64::try_from(v).unwrap_or(i64::MAX);
        let values = [
            i64::from(p.fps),
            clip(p.bits_per_second),
            clip(p.jitter_us),
            clip(p.late),
            clip(p.dropped),
            clip(hold_ns / 1_000),
        ];
        let array = JLongArray::new(env, values.len())?;
        array.set_region(env, 0, &values)?;
        Ok(array)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
