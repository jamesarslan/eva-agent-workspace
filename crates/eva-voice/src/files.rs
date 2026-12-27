//! The files that make a computer able to write down speech, each with its size and its hash. They
//! come from the makers of whisper.cpp and of transcribe.cpp. Nothing here downloads anything.
use crate::languages::for_whisper;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    pub name: &'static str,
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
}

macro_rules! program {
    ($name:literal, $bytes:literal, $sha256:literal) => {
        File { name: $name, url: concat!("https://github.com/ggml-org/whisper.cpp/releases/download/b5907/", $name), bytes: $bytes, sha256: $sha256 }
    };
}

macro_rules! model {
    ($name:literal, $bytes:literal, $sha256:literal) => {
        File { name: $name, url: concat!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/", $name), bytes: $bytes, sha256: $sha256 }
    };
}

const LINUX_X64: File = program!("whisper-bin-ubuntu-x64.tar.gz", 10_413_708, "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd");
const LINUX_ARM64: File = program!("whisper-bin-ubuntu-arm64.tar.gz", 4_623_550, "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef");
const WINDOWS_X64: File = program!("whisper-bin-x64.zip", 9_168_428, "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b");
const WINDOWS_ARM64: File = program!("whisper-bin-win-cpu-arm64.zip", 4_379_517, "4e522946827dcbc517d3cd7ee8d6cfe760e8143076924ac8513622694aa3ccfd");
const WINDOWS_CUDA: File =
    program!("whisper-bin-win-cuda-12.4.0-x64.zip", 735_571_214, "34f872ce724ca1ff0a4afca481853e5ee74250f8cb22153e499f953562846039");

/// Good at every language that Eva is likely to hear.
pub const TURBO: File = model!("ggml-large-v3-turbo-q5_0.bin", 574_041_195, "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2");
/// Good at English, and quicker on a processor. It gets every third Swedish word wrong.
pub const SMALL: File = model!("ggml-small-q5_1.bin", 190_085_487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb");

/// The library that `eva-ears` loads. Its folder has the name of the file without the end, so another
/// version never meets the model or the program of this one.
const EARS_MAC: File = File {
    name: "transcribe-native-0.6.0-macos-arm64-metal.tar.gz",
    url: "https://github.com/handy-computer/transcribe.cpp/releases/download/v0.6.0/transcribe-native-0.6.0-macos-arm64-metal.tar.gz",
    bytes: 2_823_711,
    sha256: "fd0449374270bf29e38669dbb503d9ab646b0ee6f04a6fff208f2e76c41bde2a",
};
/// Cohere Transcribe 2.0, with weights of 5 bits. It knows 14 languages, but was measured in English only.
pub const COHERE: File = File {
    name: "cohere-transcribe-2.0-Q5_K_M.gguf",
    url: "https://huggingface.co/handy-computer/cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q5_K_M.gguf",
    bytes: 1_660_023_168,
    sha256: "dc4636fdfaee6f073eedc9f596277571b0d8ae978d5cb350aea1b68f9b1d6c72",
};
/// The library in its folder.
pub const LIBRARY: &str = if cfg!(windows) {
    "transcribe.dll"
} else if cfg!(target_os = "macos") {
    "libtranscribe.dylib"
} else {
    "libtranscribe.so"
};

/// What writes English down with fewer mistakes than whisper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct English {
    pub library: File,
    pub model: File,
}

impl English {
    /// The name of the folder for the library.
    pub fn folder(&self) -> &'static str {
        self.library.name.trim_end_matches(".tar.gz")
    }
}

/// What the files are for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Computer<'a> {
    /// `macos`, `linux` or `windows`, as in [`std::env::consts::OS`].
    pub system: &'a str,
    /// `x86_64` or `aarch64`, as in [`std::env::consts::ARCH`].
    pub chip: &'a str,
    pub nvidia: bool,
}

impl Computer<'_> {
    /// The speech server for this computer, the best first. Each needs nothing else. There is none
    /// for a Mac, where Homebrew has one.
    pub fn programs(&self) -> Vec<File> {
        match (self.system, self.chip) {
            ("linux", "x86_64") => vec![LINUX_X64],
            ("linux", "aarch64") => vec![LINUX_ARM64],
            ("windows", "x86_64") if self.nvidia => vec![WINDOWS_CUDA, WINDOWS_X64],
            ("windows", "x86_64") => vec![WINDOWS_X64],
            ("windows", "aarch64") => vec![WINDOWS_ARM64],
            _ => Vec::new(),
        }
    }

    /// Only for a Mac with a chip of Apple, because it was tried nowhere else. A processor alone is too
    /// slow for this model.
    pub fn english(&self) -> Option<English> {
        ((self.system, self.chip) == ("macos", "aarch64")).then_some(English { library: EARS_MAC, model: COHERE })
    }

    /// The smaller model is enough for English alone where the processor does the work.
    pub fn model(&self, languages: &[String]) -> File {
        let english = !languages.is_empty() && languages.iter().all(|code| for_whisper(code) == Some("en"));
        let quick = self.nvidia || (self.system, self.chip) == ("macos", "aarch64");
        if english && !quick { SMALL } else { TURBO }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(system: &'static str, chip: &'static str, nvidia: bool) -> Computer<'static> {
        Computer { system, chip, nvidia }
    }

    #[test]
    fn each_computer_gets_the_files_that_run_there() {
        let names = |computer: Computer<'_>| computer.programs().iter().map(|file| file.name).collect::<Vec<_>>();
        assert_eq!(names(at("linux", "x86_64", true)), ["whisper-bin-ubuntu-x64.tar.gz"]);
        assert_eq!(names(at("linux", "aarch64", false)), ["whisper-bin-ubuntu-arm64.tar.gz"]);
        assert_eq!(names(at("windows", "x86_64", true)), ["whisper-bin-win-cuda-12.4.0-x64.zip", "whisper-bin-x64.zip"]);
        assert_eq!(names(at("windows", "x86_64", false)), ["whisper-bin-x64.zip"]);
        assert_eq!(names(at("windows", "aarch64", false)), ["whisper-bin-win-cpu-arm64.zip"]);
        assert!(names(at("macos", "aarch64", false)).is_empty() && names(at("linux", "riscv64", false)).is_empty());
    }

    #[test]
    fn only_english_on_a_processor_gets_the_small_model() {
        let list = |codes: &[&str]| codes.iter().map(|code| code.to_string()).collect::<Vec<_>>();
        let slow = at("linux", "x86_64", false);
        assert_eq!(slow.model(&list(&["en"])), SMALL);
        for (computer, languages) in [(slow, list(&[])), (slow, list(&["en", "sv"])), (at("linux", "x86_64", true), list(&["en"])), (at("macos", "aarch64", false), list(&["en"]))] {
            assert_eq!(computer.model(&languages), TURBO, "{computer:?} {languages:?}");
        }
    }

    #[test]
    fn only_a_mac_with_a_chip_of_apple_gets_the_engine_for_english() {
        let english = at("macos", "aarch64", false).english().unwrap();
        assert_eq!((english.model, english.folder()), (COHERE, "transcribe-native-0.6.0-macos-arm64-metal"));
        for other in [at("macos", "x86_64", false), at("linux", "aarch64", true), at("windows", "x86_64", true)] {
            assert_eq!(other.english(), None);
        }
    }

    #[test]
    fn every_file_is_pinned_and_comes_over_https() {
        for file in [LINUX_X64, LINUX_ARM64, WINDOWS_X64, WINDOWS_ARM64, WINDOWS_CUDA, TURBO, SMALL, EARS_MAC, COHERE] {
            assert!(file.url.starts_with("https://") && file.url.ends_with(&format!("/{}", file.name)), "{file:?}");
            assert!(file.sha256.len() == 64 && file.bytes > 1_000_000, "{file:?}");
        }
        assert_eq!(LINUX_X64.bytes + TURBO.bytes, 584_454_903, "what the page says before the download");
    }
}
