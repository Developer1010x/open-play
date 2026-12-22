//! `org.openplay.core.crypto.Pairing` native methods. Each one only converts
//! arrays and calls [`crate::facade`]; the rules live there.
//!
//! `with_env` runs the body under `catch_unwind`, so no panic crosses into the
//! JVM. Any error or panic becomes a `java.lang.RuntimeException` whose message
//! starts `Rust error: openplay pairing error <n> <NAME>` (see
//! [`ErrorCode`]) or `Rust panic:`, and the method returns 0, false or null.
//! A null array argument is an error too, never a crash.

use std::fmt;

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JByteArray, JClass};
use jni::sys::{jboolean, jint, jlong};
use jni::{Env, EnvUnowned};
use zeroize::Zeroizing;

use crate::facade::{self, registry, ErrorCode};

#[derive(Debug)]
enum Failure {
    Pairing(ErrorCode),
    Jni(jni::errors::Error),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Pairing(code) => code.fmt(f),
            Failure::Jni(e) => write!(f, "JNI: {e}"),
        }
    }
}

impl std::error::Error for Failure {}

impl From<ErrorCode> for Failure {
    fn from(code: ErrorCode) -> Self {
        Failure::Pairing(code)
    }
}

impl From<jni::errors::Error> for Failure {
    fn from(e: jni::errors::Error) -> Self {
        Failure::Jni(e)
    }
}

type Result<T> = std::result::Result<T, Failure>;

/// Copies a Java `byte[]` in. Wiped when dropped, since it may hold the code or
/// a remembered secret.
fn bytes_in(env: &Env<'_>, array: &JByteArray<'_>) -> Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(env.convert_byte_array(array)?))
}

fn bytes_out<'local>(env: &mut Env<'local>, bytes: &[u8]) -> Result<JByteArray<'local>> {
    Ok(env.byte_array_from_slice(bytes)?)
}

/// For the methods that take only a handle and return bytes.
fn handle_to_bytes<'local>(
    mut env: EnvUnowned<'local>,
    handle: jlong,
    call: fn(i64) -> facade::Result<Vec<u8>>,
) -> JByteArray<'local> {
    env.with_env(|env| -> Result<_> {
        let bytes = Zeroizing::new(call(handle)?);
        bytes_out(env, &bytes)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// For the methods that take a handle and one array.
fn handle_and_bytes<T: Default>(
    mut env: EnvUnowned<'_>,
    handle: jlong,
    array: JByteArray<'_>,
    call: fn(i64, &[u8]) -> facade::Result<T>,
) -> T {
    env.with_env(|env| -> Result<_> {
        let bytes = bytes_in(env, &array)?;
        Ok(call(handle, &bytes)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_randomHex<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> JByteArray<'local> {
    env.with_env(|env| -> Result<_> { bytes_out(env, &facade::random_hex()) })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_senderIdFor<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    install_id: JByteArray<'local>,
    receiver_fingerprint: JByteArray<'local>,
) -> JByteArray<'local> {
    env.with_env(|env| -> Result<_> {
        let install_id = bytes_in(env, &install_id)?;
        let fingerprint = bytes_in(env, &receiver_fingerprint)?;
        let id = facade::sender_id_for(&install_id, &fingerprint)?;
        bytes_out(env, &id)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_startReceiver<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    own_fingerprint: JByteArray<'local>,
) -> jlong {
    env.with_env(|env| -> Result<_> {
        let fingerprint = bytes_in(env, &own_fingerprint)?;
        Ok(registry().start_receiver(&fingerprint)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_startSender<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    typed_code: JByteArray<'local>,
    receiver_fingerprint: JByteArray<'local>,
) -> jlong {
    env.with_env(|env| -> Result<_> {
        let code = bytes_in(env, &typed_code)?;
        let fingerprint = bytes_in(env, &receiver_fingerprint)?;
        Ok(registry().start_sender(&code, &fingerprint)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_code<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| Ok(registry().code(h)?.to_vec()))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_message<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| registry().message(h))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_finish<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    peer_message: JByteArray<'local>,
) {
    handle_and_bytes(env, handle, peer_message, |h, b| registry().finish(h, b))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_makeProof<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| registry().make_proof(h))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_checkProof<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    proof: JByteArray<'local>,
) -> jboolean {
    handle_and_bytes(env, handle, proof, |h, b| registry().check_proof(h, b))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_rememberedSecret<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| {
        Ok(registry().remembered_secret(h)?.to_vec())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_authStart<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    side: jint,
    secret: JByteArray<'local>,
    receiver_fingerprint: JByteArray<'local>,
) -> jlong {
    env.with_env(|env| -> Result<_> {
        let secret = bytes_in(env, &secret)?;
        let fingerprint = bytes_in(env, &receiver_fingerprint)?;
        Ok(registry().auth_start(side, &secret, &fingerprint)?)
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_authNonce<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| registry().auth_nonce(h))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_authSetPeerNonce<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    peer_nonce: JByteArray<'local>,
) {
    handle_and_bytes(env, handle, peer_nonce, |h, b| {
        registry().auth_set_peer_nonce(h, b)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_authProof<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) -> JByteArray<'local> {
    handle_to_bytes(env, handle, |h| registry().auth_proof(h))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_authCheck<'local>(
    env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
    proof: JByteArray<'local>,
) -> jboolean {
    handle_and_bytes(env, handle, proof, |h, b| registry().auth_check(h, b))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_openplay_core_crypto_Pairing_free<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    handle: jlong,
) {
    env.with_env(|_| -> Result<_> { Ok(registry().free(handle)?) })
        .resolve::<ThrowRuntimeExAndDefault>()
}
