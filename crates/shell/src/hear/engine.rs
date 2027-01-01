//! sherpa-onnx, loaded when needed rather than linked: most of what Alkyon does works without it.
//! The structs are those of its C header (c-api.h) at the version `kit::speech` downloads.

use super::RATE;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// The layout below holds for this version alone.
const VERSION: &CStr = c"2.0.4";

type Text = *const c_char;

/// A model kind Alkyon doesn't use, by how many pointers and numbers it takes.
#[repr(C)]
struct Other<const P: usize, const N: usize> {
    texts: [Text; P],
    numbers: [c_int; N],
}

#[repr(C)]
struct FunAsr {
    texts: [Text; 6],
    numbers: [c_int; 4],
    language: Text,
    itn: c_int,
    hotwords: Text,
}

#[repr(C)]
struct Qwen {
    texts: [Text; 4],
    numbers: [c_int; 5],
    hotwords: Text,
}

#[repr(C)]
struct Model {
    encoder: Text,
    decoder: Text,
    joiner: Text,
    paraformer: Text,
    nemo_ctc: Text,
    whisper: Other<4, 3>,
    tdnn: Text,
    tokens: Text,
    threads: c_int,
    debug: c_int,
    provider: Text,
    kind: Text,
    modeling_unit: Text,
    bpe_vocab: Text,
    telespeech: Text,
    sense_voice: Other<2, 1>,
    moonshine: [Text; 5],
    fire_red: [Text; 2],
    dolphin: Text,
    zipformer: Text,
    canary: Other<4, 1>,
    wenet: Text,
    omnilingual: Text,
    medasr: Text,
    funasr: FunAsr,
    fire_red_ctc: Text,
    qwen: Qwen,
    cohere: Other<3, 2>,
    w2v_bert: Text,
    kaldi: Text,
}

#[repr(C)]
struct Config {
    rate: c_int,
    features: c_int,
    model: Model,
    lm: Other<1, 1>,
    method: Text,
    paths: c_int,
    hotwords: Text,
    hotwords_score: f32,
    rule_fsts: Text,
    rule_fars: Text,
    blank_penalty: f32,
    homophones: [Text; 3],
    ctc_graph: Other<1, 1>,
}

type Make = unsafe extern "C" fn(*const Config) -> *const c_void;
type Stream = unsafe extern "C" fn(*const c_void) -> *const c_void;
type Accept = unsafe extern "C" fn(*const c_void, c_int, *const f32, c_int);
type Decode = unsafe extern "C" fn(*const c_void, *const c_void);
type Free = unsafe extern "C" fn(*const c_void);

/// A loaded model. It stays for as long as the process does, so it is never given back.
pub struct Engine {
    model: *const c_void,
    stream: Stream,
    accept: Accept,
    decode: Decode,
    /// The result begins with its text.
    result: unsafe extern "C" fn(*const c_void) -> *const Text,
    free_result: unsafe extern "C" fn(*const Text),
    free_stream: Free,
}

fn path(p: &Path) -> Result<CString, String> {
    CString::new(p.as_os_str().as_bytes()).map_err(|_| "The speech model's folder has an unusable name".to_string())
}

impl Engine {
    pub fn load(engine: &Path, model: &Path) -> Result<Self, String> {
        let broken = |what: &str| {
            eprintln!("alkyon hear: {what}");
            "The speech model couldn't be loaded. Remove it in Settings and download it again".to_string()
        };
        let lib = path(&engine.join("libsherpa-onnx-c-api.so"))?;
        // SAFETY: a NUL-terminated path; the library finds ONNX Runtime beside itself and stays loaded.
        let lib = unsafe { libc::dlopen(lib.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            // SAFETY: dlerror's text, where there is one, lasts until the next dl call.
            let why = unsafe { libc::dlerror() };
            return Err(broken(&if why.is_null() { "no engine".into() } else { unsafe { CStr::from_ptr(why) }.to_string_lossy() }));
        }
        let find = |name: &CStr| {
            // SAFETY: `lib` is open and `name` NUL-terminated.
            let f = unsafe { libc::dlsym(lib, name.as_ptr()) };
            if f.is_null() { Err(broken(&format!("no {}", name.to_string_lossy()))) } else { Ok(f) }
        };
        // SAFETY: the function takes nothing and returns static text.
        let version = unsafe {
            let version = std::mem::transmute::<*mut c_void, unsafe extern "C" fn() -> Text>(find(c"SherpaOnnxGetVersionStr")?);
            CStr::from_ptr(version())
        };
        if version != VERSION {
            return Err(broken(&format!("sherpa-onnx {} instead of {}", version.to_string_lossy(), VERSION.to_string_lossy())));
        }
        let file = |name: &str| path(&model.join(name));
        let (encoder, decoder, joiner, tokens) = (file("encoder.int8.onnx")?, file("decoder.int8.onnx")?, file("joiner.int8.onnx")?, file("tokens.txt")?);
        // Its settings keep the weights in the file instead of copying them to memory.
        let mut provider = b"cpu:".to_vec();
        provider.extend_from_slice(file("ort.config")?.as_bytes());
        let provider = CString::new(provider).map_err(|e| e.to_string())?;
        // SAFETY: plain pointers and numbers, for which zero is valid and means "not used".
        let mut config: Config = unsafe { std::mem::zeroed() };
        config.rate = RATE as c_int;
        config.features = 80;
        config.model.encoder = encoder.as_ptr();
        config.model.decoder = decoder.as_ptr();
        config.model.joiner = joiner.as_ptr();
        config.model.tokens = tokens.as_ptr();
        config.model.provider = provider.as_ptr();
        config.model.kind = c"nemo_transducer".as_ptr();
        config.model.threads = std::thread::available_parallelism().map_or(2, |n| n.get().div_ceil(2).clamp(1, 4)) as c_int;
        config.method = c"greedy_search".as_ptr();
        // SAFETY: the types are those of c-api.h at VERSION, checked above; the texts in `config`
        // outlive the call, which copies them.
        unsafe {
            let make = std::mem::transmute::<*mut c_void, Make>(find(c"SherpaOnnxCreateOfflineRecognizer")?);
            let engine = Self {
                stream: std::mem::transmute::<*mut c_void, Stream>(find(c"SherpaOnnxCreateOfflineStream")?),
                accept: std::mem::transmute::<*mut c_void, Accept>(find(c"SherpaOnnxAcceptWaveformOffline")?),
                decode: std::mem::transmute::<*mut c_void, Decode>(find(c"SherpaOnnxDecodeOfflineStream")?),
                result: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const c_void) -> *const Text>(find(c"SherpaOnnxGetOfflineStreamResult")?),
                free_result: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*const Text)>(find(c"SherpaOnnxDestroyOfflineRecognizerResult")?),
                free_stream: std::mem::transmute::<*mut c_void, Free>(find(c"SherpaOnnxDestroyOfflineStream")?),
                model: make(&config),
            };
            if engine.model.is_null() { Err(broken("the model was refused")) } else { Ok(engine) }
        }
    }

    pub fn read(&self, sound: &[f32]) -> String {
        // SAFETY: `model` is live, the stream and its result are freed once after their last use,
        // and the text is copied before that.
        unsafe {
            let stream = (self.stream)(self.model);
            if stream.is_null() {
                return String::new();
            }
            (self.accept)(stream, RATE as c_int, sound.as_ptr(), sound.len() as c_int);
            (self.decode)(self.model, stream);
            let result = (self.result)(stream);
            let mut text = String::new();
            if !result.is_null() {
                if !(*result).is_null() {
                    text = CStr::from_ptr(*result).to_string_lossy().into_owned();
                }
                (self.free_result)(result);
            }
            (self.free_stream)(stream);
            text
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// What a C compiler makes of c-api.h 2.0.4 on 64-bit Linux.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn the_config_is_laid_out_as_in_the_header() {
        assert_eq!(size_of::<Config>(), 640);
        let at = offset_of!(Config, model);
        assert_eq!((at, at + offset_of!(Model, tokens), at + offset_of!(Model, provider), at + offset_of!(Model, kind), at + offset_of!(Model, kaldi)), (8, 104, 120, 128, 520));
        assert_eq!((offset_of!(Config, lm), offset_of!(Config, method)), (528, 544));
    }

    /// Reads a 16 kHz recording with the downloaded model: ALKYON_HEAR_WAV=file.wav.
    #[test]
    fn reads_a_recording() {
        let Some(file) = std::env::var_os("ALKYON_HEAR_WAV").filter(|_| kit::speech::ready()) else { return };
        let sound: Vec<f32> = std::fs::read(file).unwrap()[44..].as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0).collect();
        let text = Engine::load(&kit::speech::engine(), &kit::speech::model()).unwrap().read(&sound);
        println!("{text}");
        assert!(!text.is_empty());
    }
}
