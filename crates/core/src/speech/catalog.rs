//! The speech models the app offers: which languages each hears and how well, and the exact file it is.
//!
//! The figures are the engine's own measurements of these very files: the words it got wrong of people
//! reading sentences aloud ([FLEURS](https://huggingface.co/datasets/google/fleurs)), and how long eleven
//! seconds of speech took the processor of a laptop. A file is one revision of one repository, with its size
//! and SHA-256, so a model is the one that was tried here or it is refused ([`super::store`]).
//!
//! Which model stands first comes from these figures alone ([`models_for`]), and they are read for what
//! they can tell: a few hundred sentences tell two models apart only when they differ by about half a word
//! in a hundred. Where two get as many words wrong, what decides is how they write, not how small they are
//! ([`SpeechModel::steady`]).

/// A speech model that can be downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechModel {
    /// What the settings keep.
    pub id: &'static str,
    /// Its name.
    pub name: &'static str,
    /// Who made it.
    pub maker: &'static str,
    /// What it is good for, in a line.
    pub note: &'static str,
    /// Its repository on Hugging Face.
    pub repository: &'static str,
    /// The revision of it.
    pub revision: &'static str,
    /// The file's name there.
    pub remote: &'static str,
    /// The file's name on this computer.
    pub file: &'static str,
    /// The file's size in bytes.
    pub size: u64,
    /// The file's SHA-256, in hex.
    pub sha256: &'static str,
    /// The languages it hears, best first, each with how many words of a thousand it gets wrong (characters,
    /// in scripts without spaces). 0: never measured the way the others were.
    pub languages: &'static [(&'static str, u16)],
    /// It hears by itself which of them is spoken.
    pub detects: bool,
    /// It can be told which names and words to expect: in what it is told came before (Whisper, Qwen), or
    /// as words it leans towards once it has begun one by itself (the transducers of the Parakeet family).
    /// The engine says so of the file it loaded, and that is what counts when it runs; this is for the
    /// list, where nothing is loaded.
    pub words: bool,
    /// Its text is tied to the sound, piece by piece (a transducer or a CTC model): it cannot write on by
    /// itself, say a sentence over and over, or add a few polite words after the last one, as a model that
    /// writes its text the way a language model does now and then will. For dictation that is worth more
    /// than a few megabytes.
    pub steady: bool,
    /// Milliseconds a laptop's processor takes for eleven seconds of speech.
    pub work: u32,
    /// Its licence.
    pub licence: &'static str,
}

/// The small model that tells speech from anything else. It comes along with the first model.
pub const DETECTOR: SpeechModel = SpeechModel {
    id: "silero-vad",
    name: "Silero VAD",
    maker: "Silero",
    note: "Tells speech from silence and noise.",
    repository: "handy-computer/silero-vad-v6.2-gguf",
    revision: "a9b2d61c20ae4ddf3644edb34969e8185a485448",
    remote: "silero-vad-v6.2-F32.gguf",
    file: "silero-vad-v6.2-F32.gguf",
    size: 1_241_056,
    sha256: "0d871a800c420fdd5d1b17a3aea4296d1c39608f0ff4a9295eb76457eb1c88e6",
    languages: &[],
    detects: false,
    words: false,
    steady: false,
    work: 0,
    licence: "MIT",
};

/// The models made for one language, which were not measured the way the others were.
const MADE_FOR: [(&str, &str); 3] = [("sv", "kb-whisper"), ("no", "nb-whisper"), ("he", "ivrit-whisper")];
/// A model that takes a laptop's processor longer than this for eleven seconds of speech is slow.
const QUICK: u32 = 1_000;

impl SpeechModel {
    /// The model the settings call `id`.
    #[must_use]
    pub fn by_id(id: &str) -> Option<&'static Self> {
        SPEECH_MODELS.iter().find(|model| model.id == id)
    }

    /// Whether it hears `language`; any, for a person who speaks several (an empty one), when it hears
    /// which by itself.
    #[must_use]
    pub fn hears(&self, language: &str) -> bool {
        if language.is_empty() { self.detects } else { self.languages.iter().any(|(code, _)| *code == language) }
    }

    /// How many words of a thousand it gets wrong of `language`, where that was measured. Of several
    /// languages (an empty one): on average of the five that most people here speak.
    #[must_use]
    pub fn wrong(&self, language: &str) -> Option<u16> {
        let of = |language: &str| {
            let (_, wrong) = self.languages.iter().find(|(code, _)| *code == language)?;
            (*wrong > 0).then_some(*wrong)
        };
        if !language.is_empty() {
            return of(language);
        }
        let all: Option<Vec<u16>> = ["en", "nl", "de", "fr", "es"].into_iter().map(of).collect();
        all.map(|all| all.iter().sum::<u16>() / 5)
    }

    /// Whether a computer without a graphics card to speak of keeps up with it.
    #[must_use]
    pub const fn is_quick(&self) -> bool {
        self.work <= QUICK
    }

    /// Where it is downloaded from.
    #[must_use]
    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.repository, self.revision, self.remote)
    }

    /// Where a person reads about it.
    #[must_use]
    pub fn page(&self) -> String {
        format!("https://huggingface.co/{}", self.repository)
    }
}

/// The models that hear `language`, in the order to consider them: the one to take first, then the one with
/// the fewest mistakes where that is another, then the rest from good to bad. Of those that get as many
/// words wrong, one whose text is tied to the sound stands before one that may write what nobody said, and
/// only then a smaller before a larger.
#[must_use]
pub fn models_for(language: &str) -> Vec<&'static SpeechModel> {
    let mut models: Vec<_> = SPEECH_MODELS.iter().filter(|model| model.hears(language)).collect();
    // One that was not measured stands behind those that were.
    models.sort_by_key(|model| (model.wrong(language).unwrap_or(u16::MAX), !model.steady, model.size));
    let made_for = MADE_FOR.iter().find(|(code, _)| *code == language).map(|(_, id)| *id);
    let first = models.iter().position(|model| Some(model.id) == made_for).or_else(|| {
        // The best of those that are quick anywhere, unless it is wrong twice as often as the best of all.
        let best = models.first()?.wrong(language)?;
        let quick = models.iter().position(|model| model.is_quick())?;
        (models[quick].wrong(language)? <= best * 2).then_some(quick)
    });
    if let Some(first) = first {
        models[..=first].rotate_right(1);
    }
    models
}

/// The languages a model can be chosen for, by name. The first stands for a person who speaks several.
#[must_use]
pub fn languages() -> Vec<(&'static str, &'static str)> {
    let mut known: Vec<_> =
        NAMES.iter().copied().filter(|(code, _)| SPEECH_MODELS.iter().any(|model| model.hears(code))).collect();
    known.sort_by_key(|(_, name)| *name);
    known.insert(0, ("", "Several languages"));
    known
}

/// What the language `code` is called.
#[must_use]
pub fn language_name(code: &str) -> &'static str {
    if code.is_empty() {
        return "Several languages";
    }
    NAMES.iter().find(|(known, _)| *known == code).map_or("Another language", |(_, name)| name)
}

/// The languages by their code.
const NAMES: [(&str, &str); 61] = [
    ("af", "Afrikaans"),
    ("ar", "Arabic"),
    ("az", "Azerbaijani"),
    ("be", "Belarusian"),
    ("bg", "Bulgarian"),
    ("bs", "Bosnian"),
    ("ca", "Catalan"),
    ("cs", "Czech"),
    ("cy", "Welsh"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fil", "Filipino"),
    ("fr", "French"),
    ("gl", "Galician"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("hy", "Armenian"),
    ("id", "Indonesian"),
    ("is", "Icelandic"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ka", "Georgian"),
    ("kk", "Kazakh"),
    ("kn", "Kannada"),
    ("ko", "Korean"),
    ("ky", "Kyrgyz"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("mk", "Macedonian"),
    ("mr", "Marathi"),
    ("ms", "Malay"),
    ("mt", "Maltese"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sr", "Serbian"),
    ("sv", "Swedish"),
    ("sw", "Swahili"),
    ("ta", "Tamil"),
    ("tg", "Tajik"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("ur", "Urdu"),
    ("uz", "Uzbek"),
    ("vi", "Vietnamese"),
    ("yue", "Cantonese"),
    ("zh", "Chinese"),
];

/// Every speech model the app offers.
pub const SPEECH_MODELS: &[SpeechModel] = &[
    SpeechModel {
        id: "parakeet-unified-en",
        name: "Parakeet Unified",
        maker: "NVIDIA",
        note: "English only, and the best all-rounder for it.",
        repository: "handy-computer/parakeet-unified-en-0.6b-gguf",
        revision: "7e948f21b7bdbac698d3318db9d350f1096f3b6c",
        remote: "parakeet-unified-en-0.6b-Q8_0.gguf",
        file: "parakeet-unified-en-0.6b-Q8_0.gguf",
        size: 731_357_568,
        sha256: "4b50b6dd862bf6e346929aaf4f5eaacec003bfa3f56462d6c874b41ef2f38795",
        languages: &[("en", 40)],
        detects: false,
        words: true,
        steady: true,
        work: 712,
        licence: "NVIDIA Open Model License",
    },
    SpeechModel {
        id: "cohere-2-nano",
        name: "Cohere Transcribe 2 Nano",
        maker: "Cohere",
        note: "Small, quick and accurate. Detects which language you speak.",
        repository: "handy-computer/cohere-transcribe-2.0-nano-gguf",
        revision: "e964315c3683c5c767418452ccce0819f455ac11",
        remote: "cohere-transcribe-2.0-nano-Q8_0.gguf",
        file: "cohere-transcribe-2.0-nano-Q8_0.gguf",
        size: 527_797_280,
        sha256: "2afb16bce03e75f2c25aefc3dbc0eaba8734a98a6ddb3bba50147d6b6fcbcd89",
        languages: &[
            ("it", 22),
            ("es", 33),
            ("en", 40),
            ("pt", 42),
            ("de", 44),
            ("ja", 46),
            ("ko", 48),
            ("fr", 49),
            ("nl", 54),
            ("pl", 63),
            ("vi", 67),
            ("el", 81),
            ("zh", 100),
            ("ar", 104),
        ],
        detects: true,
        words: false,
        steady: false,
        work: 528,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "cohere-2",
        name: "Cohere Transcribe 2",
        maker: "Cohere",
        note: "The fewest mistakes. Quick enough with a graphics card.",
        repository: "handy-computer/cohere-transcribe-2.0-gguf",
        revision: "c5ee570b152bafdede71a08da15a10526d889209",
        remote: "cohere-transcribe-2.0-Q8_0.gguf",
        file: "cohere-transcribe-2.0-Q8_0.gguf",
        size: 2_352_361_856,
        sha256: "5541edf296d1c2eac72aa299d653ad750dc1161c8986e1a3df560c3f1507d9ca",
        languages: &[
            ("it", 20),
            ("es", 29),
            ("ja", 31),
            ("de", 33),
            ("en", 33),
            ("pt", 35),
            ("fr", 37),
            ("pl", 37),
            ("ko", 40),
            ("vi", 42),
            ("nl", 45),
            ("el", 53),
            ("zh", 76),
            ("ar", 92),
        ],
        detects: true,
        words: false,
        steady: false,
        work: 1972,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "parakeet-ultra",
        name: "Parakeet Ultra",
        maker: "Parakeet, tuned further",
        note: "25 European languages at the speed of Parakeet.",
        repository: "handy-computer/parakeet-ultra-gguf",
        revision: "a1539be1b849ea7463b88343e5277b373d0c4ea9",
        remote: "parakeet-ultra-Q8_0.gguf",
        file: "parakeet-ultra-Q8_0.gguf",
        size: 740_363_168,
        sha256: "007a59761e9258779f189df396b50d12b83bb5b79e66df4b955c230d2f2a0a59",
        languages: &[
            ("it", 23),
            ("es", 31),
            ("pt", 42),
            ("en", 43),
            ("de", 46),
            ("fr", 47),
            ("ru", 56),
            ("uk", 57),
            ("pl", 62),
            ("nl", 67),
            ("sk", 78),
            ("ro", 101),
            ("bg", 110),
            ("cs", 110),
            ("fi", 111),
            ("hr", 113),
            ("sv", 128),
            ("hu", 131),
            ("et", 144),
            ("da", 160),
            ("mt", 170),
            ("lt", 171),
            ("lv", 180),
            ("sl", 190),
            ("el", 322),
        ],
        detects: true,
        words: true,
        steady: true,
        work: 733,
        licence: "CC-BY-4.0",
    },
    SpeechModel {
        id: "parakeet-v3",
        name: "Parakeet v3",
        maker: "NVIDIA",
        note: "25 European languages. Detects which one you speak.",
        repository: "handy-computer/parakeet-tdt-0.6b-v3-gguf",
        revision: "85ac09ea12fc4b1112fa76810059364bc6adc9de",
        remote: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
        file: "parakeet-tdt-0.6b-v3-Q8_0.gguf",
        size: 739_508_576,
        sha256: "5859f77944efcd8eafa23a6350731960b2b55b2203df51f319665c807d802cc7",
        languages: &[
            ("it", 30),
            ("es", 36),
            ("en", 48),
            ("pt", 50),
            ("de", 52),
            ("fr", 53),
            ("ru", 65),
            ("uk", 68),
            ("pl", 74),
            ("nl", 77),
            ("sk", 102),
            ("cs", 123),
            ("hr", 126),
            ("ro", 126),
            ("bg", 128),
            ("fi", 133),
            ("sv", 152),
            ("hu", 161),
            ("et", 180),
            ("da", 186),
            ("mt", 206),
            ("lt", 222),
            ("lv", 238),
            ("sl", 243),
            ("el", 353),
        ],
        detects: true,
        words: true,
        steady: true,
        work: 729,
        licence: "CC-BY-4.0",
    },
    SpeechModel {
        id: "orukeet",
        name: "Orukeet",
        maker: "Parakeet, tuned further",
        note: "Parakeet v3, trained on for more European languages.",
        repository: "handy-computer/orukeet-gguf",
        revision: "c5511a3850fce1cbbfa5d94ef815966e1d99275f",
        remote: "orukeet-Q8_0.gguf",
        file: "orukeet-Q8_0.gguf",
        size: 739_508_704,
        sha256: "68cd64b2a6c3c747f0a9f109884ed75b277c266c0fb8e5888c5a9f4d824fb9f7",
        languages: &[
            ("it", 31),
            ("es", 38),
            ("en", 44),
            ("pt", 46),
            ("de", 56),
            ("fr", 62),
            ("uk", 65),
            ("ru", 67),
            ("nl", 69),
            ("pl", 74),
            ("sk", 90),
            ("cs", 102),
            ("ro", 109),
            ("bg", 111),
            ("hr", 113),
            ("fi", 119),
            ("sv", 133),
            ("hu", 135),
            ("et", 152),
            ("da", 166),
            ("mt", 172),
            ("lt", 177),
            ("lv", 195),
            ("sl", 240),
            ("el", 331),
        ],
        detects: true,
        words: true,
        steady: true,
        work: 730,
        licence: "CC-BY-SA-4.0",
    },
    SpeechModel {
        id: "nemotron-unified",
        name: "Nemotron Unified",
        maker: "NVIDIA",
        note: "25 European languages, with good punctuation.",
        repository: "handy-computer/nemotron-labs-unified-asr-0.6b-gguf",
        revision: "b4e9896606dea32ab54d35ad8751e54864fb1af2",
        remote: "nemotron-labs-unified-asr-0.6b-Q8_0.gguf",
        file: "nemotron-labs-unified-asr-0.6b-Q8_0.gguf",
        size: 740_361_088,
        sha256: "53af479a0b724cf53a4c60931bac1808f5cee6d3c0fe52bbd29a310ad8fd662c",
        languages: &[
            ("it", 33),
            ("es", 34),
            ("en", 47),
            ("pt", 48),
            ("de", 53),
            ("fr", 62),
            ("pl", 72),
            ("ru", 72),
            ("nl", 78),
            ("uk", 93),
            ("sk", 98),
            ("hr", 104),
            ("ro", 107),
            ("bg", 116),
            ("cs", 116),
            ("fi", 125),
            ("sv", 150),
            ("et", 166),
            ("hu", 169),
            ("da", 179),
            ("mt", 183),
            ("lt", 200),
            ("lv", 211),
            ("sl", 226),
            ("el", 290),
        ],
        detects: true,
        words: true,
        steady: true,
        work: 787,
        licence: "OpenMDW-1.1",
    },
    SpeechModel {
        id: "nemotron-3.5",
        name: "Nemotron 3.5",
        maker: "NVIDIA",
        note: "Made to write along: words show early without a graphics card too.",
        repository: "handy-computer/nemotron-3.5-asr-streaming-0.6b-gguf",
        revision: "53ce288f69326b415aeef030cfcb02a08a8096dd",
        remote: "nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf",
        file: "nemotron-3.5-asr-streaming-0.6b-Q8_0.gguf",
        size: 751_094_240,
        sha256: "b94545b313b3223fda7b2857a52681da813935c2127643d1e9ff0c23d988089c",
        languages: &[
            ("it", 58),
            ("es", 63),
            ("en", 79),
            ("pt", 85),
            ("hi", 86),
            ("ko", 89),
            ("de", 103),
            ("fr", 108),
            ("ru", 126),
            ("ja", 135),
            ("nl", 136),
            ("vi", 140),
            ("uk", 149),
            ("tr", 154),
            ("ar", 159),
            ("pl", 175),
            ("zh", 189),
            ("no", 192),
            ("fi", 219),
            ("bg", 220),
            ("cs", 230),
            ("sk", 232),
            ("sv", 243),
            ("hr", 262),
            ("ro", 283),
            ("da", 285),
            ("et", 318),
            ("hu", 321),
        ],
        detects: true,
        words: true,
        steady: true,
        work: 951,
        licence: "OpenMDW-1.1",
    },
    SpeechModel {
        id: "qwen3-0.6b",
        name: "Qwen3-ASR 0.6B",
        maker: "Alibaba",
        note: "Chinese, Cantonese and 28 more. Expects your own words.",
        repository: "handy-computer/Qwen3-ASR-0.6B-gguf",
        revision: "e4e16599b900eb0cb36e524514756bb92eb092b7",
        remote: "Qwen3-ASR-0.6B-Q8_0.gguf",
        file: "Qwen3-ASR-0.6B-Q8_0.gguf",
        size: 850_423_456,
        sha256: "f081b2d5e23bd669d92cc331d722a8a0681943b8e6f34b48996fd5c319b5acd8",
        languages: &[
            ("en", 42),
            ("es", 49),
            ("it", 52),
            ("ko", 58),
            ("pt", 66),
            ("de", 68),
            ("zh", 76),
            ("fr", 78),
            ("yue", 79),
            ("id", 85),
            ("ja", 86),
            ("th", 88),
            ("vi", 93),
            ("ru", 103),
            ("hi", 127),
            ("nl", 139),
            ("tr", 167),
            ("ms", 172),
            ("ar", 245),
            ("pl", 251),
            ("mk", 351),
            ("fil", 354),
            ("sv", 357),
            ("da", 361),
        ],
        detects: true,
        words: true,
        steady: false,
        work: 1860,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "qwen3-1.7b",
        name: "Qwen3-ASR 1.7B",
        maker: "Alibaba",
        note: "The larger Qwen: fewer mistakes, more work.",
        repository: "handy-computer/Qwen3-ASR-1.7B-gguf",
        revision: "0e0a596e3959c3f3f2ab7d443a5b6f0f4a4bba6f",
        remote: "Qwen3-ASR-1.7B-Q8_0.gguf",
        file: "Qwen3-ASR-1.7B-Q8_0.gguf",
        size: 2_185_030_624,
        sha256: "9a0d81792dfea2d5f278b8a63deb3ea6e02139ce42c2301f32ea19c4f77526b7",
        languages: &[
            ("it", 27),
            ("en", 32),
            ("es", 33),
            ("de", 42),
            ("pt", 44),
            ("fr", 45),
            ("ko", 46),
            ("ja", 53),
            ("id", 54),
            ("yue", 61),
            ("ru", 62),
            ("vi", 62),
            ("th", 69),
            ("zh", 71),
            ("nl", 74),
            ("hi", 78),
            ("tr", 95),
            ("ms", 104),
            ("pl", 125),
            ("ar", 149),
            ("mk", 182),
            ("sv", 197),
            ("ro", 205),
            ("da", 212),
            ("cs", 230),
            ("fil", 243),
            ("fi", 255),
            ("fa", 283),
            ("el", 292),
            ("hu", 328),
        ],
        detects: true,
        words: true,
        steady: false,
        work: 4102,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "whisper-large-v3-turbo",
        name: "Whisper large v3 turbo",
        maker: "OpenAI",
        note: "Almost any language, and the best with your own words. Wants a graphics card.",
        repository: "handy-computer/whisper-large-v3-turbo-gguf",
        revision: "d222c9f621c1128299248f2ded4d8a1820519780",
        remote: "whisper-large-v3-turbo-Q8_0.gguf",
        file: "whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_824,
        sha256: "d5e65f2b0828802ae2c231673d31982cebe3a778c95d9494a9f3efee6bd17448",
        languages: &[
            ("it", 28),
            ("es", 31),
            ("pt", 42),
            ("en", 44),
            ("de", 45),
            ("ja", 48),
            ("ko", 52),
            ("ca", 54),
            ("fr", 55),
            ("pl", 58),
            ("ru", 59),
            ("nl", 60),
            ("tr", 70),
            ("id", 72),
            ("uk", 73),
            ("fi", 83),
            ("zh", 85),
            ("ms", 86),
            ("sv", 87),
            ("no", 91),
            ("vi", 95),
            ("sk", 102),
            ("ro", 109),
            ("cs", 118),
            ("fil", 121),
            ("hr", 125),
            ("gl", 128),
            ("th", 132),
            ("el", 133),
            ("bg", 136),
            ("da", 136),
            ("bs", 148),
            ("hu", 151),
            ("ar", 155),
            ("mk", 178),
            ("et", 184),
            ("hi", 188),
            ("lv", 195),
            ("sl", 206),
            ("kk", 213),
            ("is", 214),
            ("az", 232),
            ("ur", 232),
            ("lt", 251),
            ("ta", 274),
            ("he", 297),
            ("fa", 306),
            ("sr", 324),
            ("kn", 326),
            ("sw", 340),
            ("yue", 346),
            ("af", 361),
            ("mr", 361),
            ("cy", 364),
        ],
        detects: true,
        words: true,
        steady: false,
        work: 9850,
        licence: "MIT",
    },
    SpeechModel {
        id: "parakeet-110m",
        name: "Parakeet 110M",
        maker: "NVIDIA",
        note: "English, tiny. For computers that find the others heavy.",
        repository: "handy-computer/parakeet-tdt_ctc-110m-gguf",
        revision: "1c3f0d5378fdd358905cc410a93ed9e64f52d170",
        remote: "parakeet-tdt_ctc-110m-Q8_0.gguf",
        file: "parakeet-tdt_ctc-110m-Q8_0.gguf",
        size: 135_373_280,
        sha256: "7dd44c74a331d788a4e5f8b16913b3feb29ced22cf5613aad0e0f6cd30516296",
        languages: &[("en", 61)],
        detects: false,
        words: true,
        steady: true,
        work: 199,
        licence: "CC-BY-4.0",
    },
    SpeechModel {
        id: "gigaam-multilingual",
        name: "GigaAM Multilingual",
        maker: "Sber",
        note: "Russian, the Caucasus, Central Asia and Western Europe.",
        repository: "handy-computer/gigaam-multilingual-v2-e2e-rnnt-gguf",
        revision: "900498822f139362454a97a487a9e9778ca57b01",
        remote: "gigaam-multilingual-v2-e2e-rnnt-Q8_0.gguf",
        file: "gigaam-multilingual-v2-e2e-rnnt-Q8_0.gguf",
        size: 827_548_800,
        sha256: "7918692c4479aef98a73df426df7d0487919676880f5ce667d8c484413cfaf03",
        languages: &[
            ("it", 20),
            ("es", 29),
            ("de", 39),
            ("ru", 40),
            ("ro", 42),
            ("be", 44),
            ("fr", 44),
            ("pt", 44),
            ("en", 45),
            ("hy", 45),
            ("nl", 46),
            ("pl", 46),
            ("kk", 48),
            ("ky", 59),
            ("ka", 65),
            ("az", 67),
            ("tg", 80),
            ("uz", 289),
        ],
        detects: false,
        words: false,
        steady: true,
        work: 1229,
        licence: "MIT",
    },
    SpeechModel {
        id: "gigaam-v4",
        name: "GigaAM v4",
        maker: "Sber",
        note: "Russian and English, small and quick.",
        repository: "handy-computer/gigaam-v4-e2e-rnnt-gguf",
        revision: "442d9ac7b0e71f6db48ad8021600a51bf48509c8",
        remote: "gigaam-v4-e2e-rnnt-Q8_0.gguf",
        file: "gigaam-v4-e2e-rnnt-Q8_0.gguf",
        size: 255_076_352,
        sha256: "debd6179b9948beba5c60c0944285e577f732610dd50dee1233884e4b46e3e29",
        languages: &[("ru", 44), ("en", 49)],
        detects: false,
        words: false,
        steady: true,
        work: 375,
        licence: "MIT",
    },
    SpeechModel {
        id: "granite-5",
        name: "Granite Speech 5",
        maker: "IBM",
        note: "Seven languages, and very quick.",
        repository: "17slever17/granite-speech-5.0-470m-turboctc-multilingual-GGUF",
        revision: "62f64d9d5ad35989b06caf199cafe7155944a22b",
        remote: "granite-speech-5.0-470m-turboctc-multilingual-Q8_0.gguf",
        file: "granite-speech-5.0-470m-turboctc-multilingual-Q8_0.gguf",
        size: 505_663_136,
        sha256: "f3efdc05b85b3a764bb5bb7022e69f61cafcecc11605c881c6396a6ed07ec91b",
        languages: &[("de", 0), ("en", 0), ("es", 0), ("fr", 0), ("it", 0), ("ja", 0), ("pt", 0)],
        detects: true,
        words: false,
        steady: true,
        work: 450,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "kb-whisper",
        name: "KB-Whisper",
        maker: "National Library of Sweden",
        note: "Made for Swedish.",
        repository: "KBLab/kb-whisper-medium",
        revision: "0abe10b9d7f75d0902656e5c06c5c4d549604dc5",
        remote: "ggml-model-q5_0.bin",
        file: "kb-whisper-medium-q5_0.bin",
        size: 539_212_484,
        sha256: "7f8762e0ade9e0073674c0d5acae942a0b1ea98add9baa008ee89c94eaba43d0",
        languages: &[("sv", 0)],
        detects: false,
        words: true,
        steady: false,
        work: 6000,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "nb-whisper",
        name: "NB-Whisper",
        maker: "National Library of Norway",
        note: "Made for Norwegian.",
        repository: "NbAiLab/nb-whisper-medium",
        revision: "0ed074d5985bd56ca4140159a9dbffbc3fb5117e",
        remote: "ggml-model-q5_0.bin",
        file: "ggml-model-q5_0.bin",
        size: 539_212_484,
        sha256: "18733de634af639a43b0f8c5f5a2ea0920de4c5b32a5570ec130981581c0e5e7",
        languages: &[("no", 0)],
        detects: false,
        words: true,
        steady: false,
        work: 6000,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "ivrit-whisper",
        name: "ivrit.ai Whisper",
        maker: "ivrit.ai",
        note: "Made for Hebrew. Wants a graphics card.",
        repository: "adolan/ivrit-whisper-large-v3-turbo-gguf",
        revision: "a12befaff80add995ac6a8fe10cbb7f38438c7b5",
        remote: "ivrit-whisper-large-v3-turbo-Q8_0.gguf",
        file: "ivrit-whisper-large-v3-turbo-Q8_0.gguf",
        size: 886_381_536,
        sha256: "23756afa3d3c52cd3cb55e259c8373373eba6d19c3858a67531ba2772b7f272f",
        languages: &[("he", 0)],
        detects: false,
        words: true,
        steady: false,
        work: 9850,
        licence: "Apache-2.0",
    },
    SpeechModel {
        id: "qwencleo",
        name: "QwenCleo",
        maker: "Alibaba, tuned further",
        note: "Made for Arabic as it is spoken in Egypt.",
        repository: "reomar15/QwenCleo-ASR-transcribe-cpp-GGUF",
        revision: "08c66976a0496e1e3f1a88965eea123631e634fa",
        remote: "QwenCleo-ASR-1.7B-Q8_0.gguf",
        file: "QwenCleo-ASR-1.7B-Q8_0.gguf",
        size: 2_185_030_816,
        sha256: "43bae9d5d7a26684b4a0faf1abc6e872b5825cc9147dbb7200da9ff4c5d12f87",
        languages: &[("ar", 0)],
        detects: false,
        words: true,
        steady: false,
        work: 4102,
        licence: "Apache-2.0",
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_is_one_exact_file() {
        for (at, model) in SPEECH_MODELS.iter().chain([&DETECTOR]).enumerate() {
            assert!(model.sha256.len() == 64 && model.sha256.bytes().all(|c| c.is_ascii_hexdigit()), "{}", model.id);
            assert!(model.revision.len() == 40, "{}: a revision, never a branch", model.id);
            assert!(model.size > 1_000_000);
            let plain = |name: &str| !name.contains(['/', '\\', ':']) && !name.starts_with('.');
            assert!(plain(model.file) && plain(model.remote), "{}", model.id);
            let others = || SPEECH_MODELS.iter().skip(at + 1);
            assert!(others().all(|other| other.id != model.id && other.file != model.file), "{}", model.id);
            for (code, _) in model.languages {
                assert!(NAMES.iter().any(|(known, _)| known == code), "{code} has a name");
            }
        }
    }

    #[test]
    fn the_first_model_for_a_language_is_the_one_to_take() {
        let ids = |language| models_for(language).iter().map(|model| model.id).collect::<Vec<_>>();
        assert_eq!(ids("en")[0], "parakeet-unified-en", "as good as any quick one, and it writes only what it hears");
        assert_eq!(ids("")[0], "cohere-2-nano", "for who speaks several");
        assert_eq!(ids("de")[..2], ["cohere-2-nano", "cohere-2"], "then the one with the fewest mistakes");
        assert_eq!(ids("sv")[0], "kb-whisper");
        assert_eq!(ids("tr")[0], "whisper-large-v3-turbo", "nothing quick comes near it");
        for (language, name) in languages() {
            assert!(!ids(language).is_empty(), "{name}");
        }
    }

    #[test]
    fn of_two_that_hear_as_well_the_one_tied_to_the_sound_stands_first() {
        let (unified, nano) = (SpeechModel::by_id("parakeet-unified-en"), SpeechModel::by_id("cohere-2-nano"));
        let (Some(unified), Some(nano)) = (unified, nano) else { panic!("both are offered") };
        // The case the rule is for: the same mistakes in English, and the smaller one is not the steady one.
        assert_eq!(unified.wrong("en"), nano.wrong("en"));
        assert!(unified.steady && !nano.steady && nano.size < unified.size);
        let english = models_for("en");
        let place = |id: &str| english.iter().position(|model| model.id == id);
        assert!(place(unified.id) < place(nano.id));
        // Fewer mistakes still count for more than how a model writes.
        let german = models_for("de");
        let place = |id: &str| german.iter().position(|model| model.id == id);
        assert!(place("cohere-2-nano") < place("parakeet-ultra"));
        // What writes like a language model is never called steady.
        for model in SPEECH_MODELS {
            let writes_freely = ["whisper", "qwen", "cohere"].iter().any(|kind| model.id.contains(kind));
            assert!(!(writes_freely && model.steady), "{}", model.id);
        }
    }

    #[test]
    fn the_list_says_of_a_model_what_the_engine_does_with_your_words() {
        // The engine gives its Parakeet family's transducers the words (`docs/prompting.md` of transcribe.cpp,
        // and proven here with Parakeet Unified: "Bond X" is written "BondX" once that is one of them).
        let told = |id: &str| SpeechModel::by_id(id).is_some_and(|model| model.words);
        let family = ["parakeet-unified-en", "parakeet-ultra", "parakeet-v3", "orukeet", "nemotron-unified"];
        assert!(family.iter().chain(&["nemotron-3.5", "parakeet-110m"]).all(|id| told(id)));
        assert!(told("qwen3-1.7b") && told("whisper-large-v3-turbo"));
        // Cohere's has no place for them, nor have the others' own decoders.
        assert!(!told("cohere-2") && !told("cohere-2-nano") && !told("gigaam-v4") && !told("granite-5"));
    }

    #[test]
    fn one_who_speaks_several_languages_is_offered_only_what_hears_which() {
        assert!(models_for("").iter().all(|model| model.detects));
        assert_eq!(languages()[0], ("", "Several languages"));
        assert_eq!(language_name("nl"), "Dutch");
    }
}
