# What writes down your speech

You press the microphone in the message box and speak. This page is about the part that turns the sound into words: what it is, how it gets there, and how fast it is. The commands are under [`eva voice`](commands.md#eva-voice), the routes under [Speech for the message box](api-newer.md#speech-for-the-message-box).

Speech is written down on the computer that runs your Eva: by [whisper.cpp](https://github.com/ggml-org/whisper.cpp), and on a Mac with Apple's own chip English goes to a second model that hears it better. When you open the Eva of another computer of yours, the sound goes there. In the Eva app on a Mac, macOS can do it instead. Nothing of it goes to a company or to a model that answers you.

## Which engine is used

Eva looks for one each time you start to speak and takes the first that is there:

1. **A speech server** that you run yourself, at `speech_url` under `[recordings]` in `eva.toml` (`http://127.0.0.1:4330` when nothing is set). Eva uses the same one for the words of a video. If the address belongs to another computer, your speech goes to that computer.
2. **Her own speech servers**, with their models in `<EVA_HOME>/speech/`: `whisper-server`, and on a Mac with Apple's own chip also `eva-ears` for English. Eva starts them when you begin to speak and stops them after 10 minutes without speech, and when Eva ends. The first words after a start take longer, because the models are loaded.
3. **`whisper-cli`** with a model in `<EVA_HOME>/speech/`. The words come when you stop.

`eva voice` says whether one of them works, and `eva doctor` says which.

## English on a Mac with Apple's own chip

`eva-ears` is a small program of Eva. It loads the library of [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT licence) and the model [Cohere Transcribe 2.0](https://huggingface.co/CohereLabs/cohere-transcribe-2.0) (Apache 2.0 licence), which runs on your Mac only. It has the name of a company, but nothing goes there. We took it because it wrote fewer wrong words than whisper in English, above all with noise; the [numbers](#how-fast-and-how-right-it-was) are below.

- **English is your only language:** it does all the work. Whisper is not needed, and neither is Homebrew.
- **Several languages:** whisper finds out which one you speak, and writes down all but English. Without whisper only English is written down.
- **It gets stuck:** when it writes the same words again and again, whisper gets the sound once more.
- **It does not start:** Eva waits up to 15 seconds for it, once, and then whisper does everything. Without whisper the take ends with a message, and the next press offers whisper. Where Homebrew is missing, and whisper cannot come, it tries the same engine again.

It uses about 2.0 GB of memory while it runs, and whisper about 1.0 GB. On other computers whisper does all the work, because we could not try the second model there.

## The engine of macOS

The Eva app on a Mac uses it when you chose one language other than English and the Mac has it, or when there is no speech model. [Speaking to Eva](voice.md#who-writes-the-words-down) has the whole list.

- **macOS 26 and newer:** Apple's `SpeechAnalyzer`. It needs the microphone and no other permission. Apple has two listeners for it. Eva takes the newer one where it knows your language, and dictation for the others, such as Swedish and Turkish. Only dictation takes the names of your projects and agents as a hint.
- **macOS 13 to 15:** `SFSpeechRecognizer`, and only for languages that it writes down on the Mac. macOS asks for a second permission, Speech Recognition. An app that was built without Apple's SDK for macOS 26 uses this one everywhere.

macOS keeps the languages for all programs. When one is missing, the app offers it, and macOS downloads it from Apple after you press **Get it**. Eva does not know the size before. If you stop it or it fails, Eva tells macOS not to go on with it later.

The engine writes down one language in a take. We tried to let several listen at once and to take the surest one, but only English was there to try it with. So with several languages Eva prefers the speech model.

## Setting the speech model up

Nothing is downloaded before you ask for it. The first press on the microphone says how large the download is and offers **Get it**; `eva voice setup` does the same in a terminal. It works only on the computer that runs Eva, not from a phone or through a proxy.

| Computer | What Eva gets | Download |
|---|---|---|
| Mac with Apple's own chip, English only | the library and the model for English | 1,663 MB |
| The same, several languages | `whisper-cpp` from [Homebrew](https://brew.sh) and its model first, then the two for English. You can speak as soon as the first part is there. Without Homebrew Eva gets only the part for English. | 2,237 MB and what Homebrew needs |
| Mac with an Intel chip | `whisper-cpp` from Homebrew, and the model. Without Homebrew Eva offers nothing here. | 574 MB and what Homebrew needs |
| Linux, x86-64 or ARM | the program from whisper.cpp for the processor, and the model | 584 or 579 MB |
| Windows with an NVIDIA card | the program for the card, and the model. If that program does not start, Eva gets the one for the processor. | 1,310 MB |
| Windows, other | the program for the processor, and the model | 583 or 578 MB |

The model for all languages is `ggml-large-v3-turbo-q5_0`. If English is the only language you chose and the processor does the work, Eva takes the smaller `ggml-small-q5_1` (190 MB): it is quicker, but gets many words of other languages wrong. When you add a language later, Eva offers the large one. The model for English is `cohere-transcribe-2.0-Q5_K_M`, with version 0.6.0 of the library.

If whisper is here already, nothing changes until you want it: after you have spoken, the line offers the model for English once, and the list of languages keeps the offer.

Eva knows the size and the SHA-256 hash of each file and refuses any other. Before she says that speech is ready, she starts the program with its model and has it write down a second of silence. A download that was stopped goes on where it was. Until everything works it stays in `<EVA_HOME>/speech/new`, so a failed setup changes nothing.

The Linux program needs glibc 2.34 or newer (Ubuntu 22.04, Debian 12, Fedora 35 and later).

## A graphics card on Linux

The program that Eva downloads for Linux uses the processor, so words take a few seconds there. With a graphics card, run your own server once and leave it running. Build it as the [whisper.cpp README](https://github.com/ggml-org/whisper.cpp#nvidia-gpu-support) describes, with `-DGGML_CUDA=1` for NVIDIA or `-DGGML_VULKAN=1` for others, and start it:

```sh
whisper-server --host 127.0.0.1 --port 4330 --model ggml-large-v3-turbo-q5_0.bin
```

The next press on the microphone finds it, without a restart of Eva. For another address set `speech_url` under `[recordings]` in `eva.toml` and restart Eva.

## Languages

You can choose one to five languages, in the list at the microphone or with `eva voice languages en sv`. Until you do, a page uses the languages of the browser, and the line asks for yours while you speak. With one, Eva writes everything down as that language. With several she finds out which of them you speak from the first second and a half, and goes on looking until there are six seconds of speech. The first words show up about a second later than with one language. She never takes a language that is not on your list. A single word can be too little to tell: then it is sometimes written down as another language of your list.

You can change the language in the middle: make a pause of more than half a second, and speak for at least two seconds in the new one. Eva looks for the language after each such pause, and writes each part down in its own. Within a sentence she does not notice a change. When she is not sure, or when there were fewer words, she takes the language from before the pause. An engine that needs more than two and a half seconds for every answer looks again only after about twenty seconds of speech.

## Names

The names of your projects, agents and models help in two ways.

- `whisper-server` gets them as a hint. `whisper-cli` does not, because everybody on a computer can see what a program is started with. When whisper repeats the list of names instead of writing down what you said, or goes round in circles, Eva asks it once more without the list.
- After any engine Eva puts the spelling right herself: "demo forest" becomes `demo-forest`, "Eva D" becomes `eva-d`. All letters have to be there in this order, and only names with a sign, a digit or a capital inside are changed. A name of fewer than six letters is put together only when one of its parts is a single letter or digit, so "to do" stays as it is even if a project is called `to-do`. A longer one is always put together: with a project `sign-in`, "sign in" becomes `sign-in`. So Eva never swaps one word for another. In 363 texts that were right already she changed none.

A name that was heard as other words stays wrong. We tried to let a language model repair such words. It harmed 8 of 363 right texts, took 2 to 8 seconds, and sent the text to a model before you had read it, so Eva does not do it.

## How the words come

While you speak, Eva looks at the newest sound about once a second, and at once when you pause, and shows what she understood so far. These words can still change. After a pause they stay, once ten seconds of speech came before it: an engine understands a whole sentence better than half of one. At the end the whole text goes into the message box, where you can change it before you send it.

An engine that needs more than a second for a look does not keep up with speech. Eva then shows nothing before the end and writes longer pieces down while you speak, so that little is left to do when you stop.

When you stop, a look that is still running is ended. A server with a graphics card notices that only after the first part of its work, so on a busy Mac the text can come up to a second later. If you had already paused, that look has everything, and its words are the text. A soft last word is enough for her to write it all down once more, because a missing word is worse than a second of waiting.

## The sound of the microphone

Eva asks the browser not to take noise out of the sound. That filter is made for people who listen on the phone. It also takes away soft parts of speech, and both engines wrote more wrong words with it. Eva keeps the browser's echo filter and its volume control.

Eva also gets ready for the sound while the browser opens the microphone, so the first word is not cut. She needs no loudspeaker for it: a sound output that hangs does not stop the microphone in browsers that allow this, such as Chrome and Edge.

## How fast and how right it was

### English, before and now

On 23 December 2026 we played recordings of people into the microphone of Chromium (without a window), with English as the only language, and compared the text in the message box: before, with whisper, the browser's filter against noise and cuts after five seconds, and now. It was a Mac with an M3 Max chip that was busy with other work.

| Recordings | Words | Wrong before, of 100 | Wrong now, of 100 |
|---|---|---|---|
| 58 short sentences and commands, quiet, 26 of them from people with a named accent, 8 from across a room | 574 | 12.4 | 6.8 |
| 50 of them with the noise of a fan and of other voices, 12 dB below the speech | 502 | 19.5 | 7.2 |
| 35 longer ones, with pauses in the middle of sentences | 1,394 | 7.0 | 3.7 |
| One paragraph read slowly by 8 people with a Swedish or Turkish accent, 30 seconds each | 552 | 3.1 | 3.6 |

In the noisy ones none got worse and 24 got better. In the short quiet ones 17 got better and 3 worse. The last row did not get better: there whisper was as good. From across the room more words were wrong than from nearby, before and now.

With English, Swedish and Turkish on the list the short sentences went from 12.0 to 6.6 wrong words of 100. The Swedish and Turkish sentences stayed as they were, because whisper still writes them down.

Later that day somebody who had not built it repeated it with recordings that nobody had used before, of other people and other sentences. "Uh" and "um" were not counted, and three recordings that end before their text does were left out.

| Recordings | Words | Wrong before, of 100 | Wrong now, of 100 |
|---|---|---|---|
| 13 parts of conversations, by people with accents from everywhere | 269 | 24.5 | 4.1 |
| 15 sentences read by people with accents from everywhere | 146 | 12.3 | 7.5 |
| 28 short commands from across a room | 237 | 20.7 | 11.0 |
| 8 short commands from nearby | 62 | 8.1 | 6.5 |
| 24 sentences from talks about research | 368 | 8.7 | 7.3 |
| 16 sentences about software with names in them, read by computer voices | 219 | 18.3 | 11.0 |
| 22 sentences with music behind them | 239 | 14.6 | 10.5 |
| 8 sentences of people, turned down to a tenth and to hardly anything, and 4 whispered by a computer voice | 272 | 14.3 | 12.9 |
| One paragraph read slowly by 14 other people with a Swedish or Turkish accent | 966 | 1.4 | 2.1 |

Of the 88 takes in the first five rows 37 got better and 7 worse. The last row got worse: people who read slowly and clearly are understood by whisper at least as well, and the second model now and then writes a word twice.

With English, Swedish and Turkish on the list the same 88 takes went from 15.4 to 6.8 wrong words of 100, and the slow paragraph from 1.8 to 2.2. No English of a person was taken for another language, but that of a Swedish and a Turkish computer voice was, before and now.

We changed how Eva finds the language after we had seen these recordings. So for that we fetched others once more: Swedish and Turkish sentences of 24 new people, and new English sentences from the same talks.

| Recordings, with three languages on the list | Words | Wrong before, of 100 | Wrong now, of 100 |
|---|---|---|---|
| 12 sentences in Swedish | 112 | 26.8 | 20.5 |
| 12 sentences in Turkish | 104 | 8.7 | 5.8 |
| 16 takes put together from two of them: a sentence in one language, a pause, and a sentence in another | 373 | 23.9 | 12.3 |

In these 16 takes 4 of the 32 sentences were lost before and 2 now. In 20 such takes from the recordings before, with which we had found the rule, it went from 21.3 to 19.1: the sentence after the pause got better, and the one before it a little worse, with 3 of 20 lost instead of 1. All 3 were Turkish, by speakers whom whisper takes for Icelandic now and then, and there the longer pieces of today came out worse than the short ones of before. One of the 12 Swedish sentences was taken for English and came out as nonsense. The two languages in a take were spoken by two people. How it is when one person changes the language is not measured.

The second model is not better at everything. It writes down "uh" and "um", which Eva takes out again, and words that were said twice, which stay. A comma may be left where the "uh" was. In 12 sentences with names of programs and agents, read by computer voices, some of them Swedish or Turkish ones reading English, it got 27 of 143 words wrong and whisper 21. In sentences of a real person about software it had been the better one (106 of 131 names right, whisper 99).

With English alone it is quicker than before. With several languages the first words of English come sooner, and the text after the end comes up to half a second later. We measured the old and the new version one after the other and side by side, with `eva voice measure` and 9 to 18 recordings each time, two or three times, on a Mac that was busy with other work. The usual (middle) times were:

| | First words | Text after the end |
|---|---|---|
| English only, before | 1.1 to 1.4 s | 0.3 to 0.5 s |
| English only, now | 0.8 to 0.9 s | 0.2 s |
| English, one of three languages, before | 2.5 to 2.8 s | up to 0.4 s |
| English, one of three languages, now | 1.3 to 1.6 s | 0.5 to 0.9 s |
| Swedish and Turkish, two of three languages, before | 2.5 to 3.1 s | 0.4 to 0.9 s |
| Swedish and Turkish, two of three languages, now | 2.5 to 3.4 s | 0.9 to 1.2 s |

After a take in which you changed the language, the text came 1.6 seconds after the end, and 1.2 before, because each part is written down on its own.

If you speak another language than the ones on your list, the text can be nonsense: the second model writes English whatever it hears.

### Where the recordings come from

The people in these tests are from public collections of speech. None of their recordings is part of Eva.

| Recordings | Source |
|---|---|
| Sentences by people with a named accent, or with accents from everywhere | Common Voice 17 |
| Short commands, from nearby and from across a room | SLURP |
| The paragraph read slowly | Speech Accent Archive |
| The longer ones with pauses | put together from recordings of these three |
| Conversations | EdAcc |
| Sentences from talks about research | ACL 60/60 |
| Swedish and Turkish sentences | FLEURS at first, Common Voice 17 for the 24 new people |
| The sentences of a real person about software | Moroccan-Accent English Coding & Developer Dictation Speech Dataset |
| People in "All engines" | FLEURS |
| Computer voices, also the whispering one | the voices of macOS, with `say` |

Which music, and which noise of a fan and of voices, was mixed in was not written down.

### All engines

The rest of this page was measured on the same Mac with `eva voice measure` and recordings from files, of people reading and of computer voices, some of them with noise, before the second model and the longer pieces were there. The times are the usual (middle) ones.

| Engine | First words | Text after the end |
|---|---|---|
| Large model, graphics part of the Mac, one language | 1.5 to 1.7 s | 0.6 to 0.7 s |
| The same, one of three languages, 7 to 10 seconds of speech | 2.7 s | 0.6 s |
| The same, one of three languages, up to 6 seconds of speech | 2.6 to 2.8 s | 0.8 to 0.9 s |
| Large model with `whisper-cli` | none | 3.2 s |
| Large model, processor only | none | 4.9 s |
| macOS 27 in the Eva app, English | 1.2 s, with people 2.1 s | 0.1 to 0.2 s |

The first three rows are from 55 recordings in English, Swedish and Turkish, rows four and five from 16. The slowest answers took 1.2 seconds with one language, 2.6 with three, 4.2 with `whisper-cli` and 6.8 on the processor. Of the 29 recordings of up to 6 seconds, 4 showed no words before the end with one language and 7 to 13 with three.

The mistakes were counted in 70 recordings, 35 of people and 35 of computer voices. German had computer voices only. Of 100 words of people, the large model got 9 wrong in English, 12 in Turkish and 19 in Swedish. With computer voices it was 0 to 3. A number that was written with digits, or a compound word that was written in two, counts as wrong. The small model got 45 of 100 Swedish words wrong, in 4 recordings with 38 words. That is why Eva takes it for English alone and only without a graphics card.

The row for macOS is from 34 English files, written down by the app itself with `eva-app hear`. The slowest answer took 0.4 seconds. Of 100 words of people, the newer listener of Apple got 11 wrong, of computer voices 2, and 7 with noise mixed in. It takes no hints, so a name like `eva-d` comes out wrong. Dictation got 14 of 100 words of the same people wrong in a try outside the app. How well it writes Swedish and Turkish is not measured, because these languages were not on the Mac.

After **Try again**, or when you change the language, the Mac gets the whole sound once more. A minute of speech then took 1.5 seconds with the newer listener and 11 seconds with dictation, both in English. You see the words come while you wait.

Not measured: a graphics card on Linux or Windows, and the programs that Eva downloads for Linux and Windows. Two of them, for x86-64 Linux and for Windows without an NVIDIA card, were checked and unpacked, but none was started.

Whisper sometimes ends a long piece early and leaves out its last sentences. When there is still speech after its last word, Eva has the rest written down in another request.

Whisper can also invent words when there is loud noise and nobody speaks, for example a line of thanks. Eva sends no quiet sound, no click, and no steady noise unless it is loud, drops notes such as `[Music]`, and you see the text before you send it. We played her 24 noises such as typing, a vacuum cleaner, coughing and wind, and 3 takes with silence. Whisper wrote something down in 8 of the 27, the second model in none. Neither knows that a song is not you: we played 11 pieces of music, each softly and loudly, and whisper wrote something down in 6 of the 22 takes, the second model in 16, mostly the words that were sung.

Measure your own computer with recordings of your voice:

```sh
eva voice try hello.wav
eva voice measure my-recordings.tsv
```

## What stays where

- The sound is held in memory until its piece is written down, and then dropped. Eva writes no sound, no words and no hint into a file, a log or an error message.
- Eva's own speech servers listen on `127.0.0.1` only, on a free port and below a random path. What they print is thrown away. `whisper-cli` gets the sound on its standard input, not as a file.
- A server that you run yourself has its own habits. Look at how you start it if you do not want it to keep files or logs. Without `--convert`, `whisper-server` writes no sound to the disk.
- A recording can last 10 minutes. Four can be written down at once. One without news from its page for 20 seconds is dropped.
