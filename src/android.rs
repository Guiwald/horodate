//! Pont JNI vers `MainActivity` (java/fr/guiwald/horodate/MainActivity.java).
//!
//! Android ne renvoie le résultat d'un sélecteur de fichiers qu'à `onActivityResult`, que
//! `NativeActivity` ne transmet pas au code natif : `MainActivity` l'étend et rappelle
//! `nativeOnDocument`, enregistrée ici au démarrage.

use std::ffi::c_void;
use std::sync::Mutex;

use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jint;
use jni::{JNIEnv, JavaVM, NativeMethod};

struct Contexte {
    vm: JavaVM,
    activite: GlobalRef,
}

static CONTEXTE: Mutex<Option<Contexte>> = Mutex::new(None);

type Rappel = Box<dyn Fn(i32, Option<String>) + Send + Sync>;
static RAPPEL_DOCUMENT: Mutex<Option<Rappel>> = Mutex::new(None);

fn txt(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// À appeler au début de `android_main`, avant Slint.
pub fn init(app: &slint::android::AndroidApp) -> Result<(), String> {
    // Safety : pointeurs fournis par android-activity, valables tant que l'activité vit.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }.map_err(txt)?;
    let activite = unsafe { JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    let globale = {
        let mut env = vm.attach_current_thread_permanently().map_err(txt)?;
        let globale = env.new_global_ref(&activite).map_err(txt)?;
        let classe = env.get_object_class(&activite).map_err(txt)?;
        env.register_native_methods(
            &classe,
            &[NativeMethod {
                name: "nativeOnDocument".into(),
                sig: "(ILjava/lang/String;)V".into(),
                fn_ptr: native_on_document as *mut c_void,
            }],
        )
        .map_err(txt)?;
        globale
    };
    *CONTEXTE.lock().unwrap() = Some(Contexte { vm, activite: globale });
    Ok(())
}

extern "system" fn native_on_document(mut env: JNIEnv, _classe: JClass, requete: jint, uri: JString) {
    let uri = if uri.is_null() { None } else { env.get_string(&uri).ok().map(String::from) };
    if let Some(rappel) = RAPPEL_DOCUMENT.lock().unwrap().as_ref() {
        rappel(requete, uri);
    }
}

/// Rappel appelé (sur le fil Java) quand le sélecteur de fichiers se ferme.
pub fn sur_document(rappel: impl Fn(i32, Option<String>) + Send + Sync + 'static) {
    *RAPPEL_DOCUMENT.lock().unwrap() = Some(Box::new(rappel));
}

fn avec_env<R>(f: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<R>) -> Result<R, String> {
    let garde = CONTEXTE.lock().unwrap();
    let ctx = garde.as_ref().ok_or("JNI non initialisé")?;
    let mut env = ctx.vm.attach_current_thread().map_err(txt)?;
    let r = f(&mut env, ctx.activite.as_obj());
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
        return Err("exception Java".into());
    }
    r.map_err(txt)
}

/// Ouvre le sélecteur « Créer un document » (Drive, stockage local…).
pub fn creer_document(requete: i32, nom: &str, mime: &str) -> Result<(), String> {
    avec_env(|env, activite| {
        let nom = env.new_string(nom)?;
        let mime = env.new_string(mime)?;
        env.call_method(
            activite,
            "createDocument",
            "(ILjava/lang/String;Ljava/lang/String;)V",
            &[JValue::Int(requete), (&nom).into(), (&mime).into()],
        )?;
        Ok(())
    })
}

/// Écrit `donnees` dans le document `uri` (remplace son contenu). Rend le mode d'ouverture utilisé.
pub fn ecrire(uri: &str, donnees: &[u8]) -> Result<String, String> {
    let reponse = avec_env(|env, activite| {
        let uri = env.new_string(uri)?;
        let tableau = env.byte_array_from_slice(donnees)?;
        let r = env
            .call_method(
                activite,
                "writeUri",
                "(Ljava/lang/String;[B)Ljava/lang/String;",
                &[(&uri).into(), (&tableau).into()],
            )?
            .l()?;
        let r = JString::from(r);
        let s: String = env.get_string(&r)?.into();
        Ok(s)
    })?;
    match reponse.strip_prefix("ok:") {
        Some(mode) => Ok(mode.to_string()),
        None => Err(reponse),
    }
}

/// La permission d'écrire dans `uri` survit-elle au redémarrage de l'app ?
pub fn persiste(uri: &str) -> bool {
    avec_env(|env, activite| {
        let uri = env.new_string(uri)?;
        env.call_method(activite, "isPersisted", "(Ljava/lang/String;)Z", &[(&uri).into()])?.z()
    })
    .unwrap_or(false)
}

/// Skia précompilé (skia-bindings 0.157) vient d'un NDK plus récent que le r28c, dont la libc++ exporte
/// `std::__ndk1::__hash_memory`. La libc++ statique du r28c ne l'a pas : sans elle, `dlopen` échoue.
/// Il suffit d'une empreinte déterministe (seules les tables de hachage internes de Skia l'utilisent) :
/// MurmurHash64A. À retirer si le NDK passe en r29 ou plus.
#[unsafe(no_mangle)]
pub extern "C" fn _ZNSt6__ndk113__hash_memoryEPKvm(ptr: *const u8, len: usize) -> usize {
    const M: u64 = 0xc6a4_a793_5bd1_e995;
    const R: u32 = 47;
    let donnees = if ptr.is_null() || len == 0 {
        &[][..]
    } else {
        // Safety : contrat de libc++, `ptr` désigne `len` octets lisibles.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let mut h: u64 = 0x9747_b28c ^ (len as u64).wrapping_mul(M);
    let mut morceaux = donnees.chunks_exact(8);
    for m in &mut morceaux {
        let mut k = u64::from_le_bytes(m.try_into().unwrap());
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h ^= k;
        h = h.wrapping_mul(M);
    }
    let reste = morceaux.remainder();
    if !reste.is_empty() {
        let mut k = 0u64;
        for (i, &o) in reste.iter().enumerate() {
            k |= (o as u64) << (8 * i);
        }
        h ^= k;
        h = h.wrapping_mul(M);
    }
    h ^= h >> R;
    h = h.wrapping_mul(M);
    h ^= h >> R;
    h as usize
}
