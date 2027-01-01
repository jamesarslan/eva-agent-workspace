# Speaking to Eva

Press the microphone in the message box, say what you want, and press it again. Your words stand in the box as text. Read them, change them if you like, and send them.

You can dictate a question, choose a project and dictate a file change in the same chat. On a paired computer, choose the chat under the computer that should do the work. The microphone uses the device in your hand. Review the text and destination before sending.

For a separate terminal job, choose **+ → Separate Work session**. In the dialog the microphone is beside **Add files**. **Return draft to chat** brings the edited text back before you start the session. Finish dictation first.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="images/voice-dark.png">
    <img alt="The message box of Chat while somebody speaks: the words so far stand above the text, with the languages and the computer that writes them down" src="images/voice-light.png" width="720">
  </picture>
</p>

It works the same in Chat and in every Work session, also while an agent works. Each chat and each session has its own message box, so the words go to the agent whose box you speak into.

## How it works

- **Press** the microphone, or `Cmd+I` on a Mac and `Ctrl+I` elsewhere. It listens until you press again.
- **Or hold it down** while you speak. It ends when you let go.
- The line above the text shows what is understood so far. When you end, the whole text goes to where the cursor is. Undo takes it back in one step.
- You can type while you speak.
- You need not wait for the text. Press again and speak on while the words before are still written down; they go in first.
- **Send** or **Enter** while you speak ends it, puts the words in and sends the message once.
- **Escape** ends it and writes nothing. After a longer speech, **Bring back** stays for 10 seconds.

Eva never sends a message because you stopped speaking. What you say is only text in the box: it cannot allow anything, answer a question of an agent or change a setting. If you say "yes, allow it", those words stand in the box.

These also end it, and your words stay in the box: a minute without speech, ten minutes in all, a microphone that is unplugged, a computer that sleeps, a page that is hidden for half a minute (on a phone at once), and another tab of Eva that starts to listen. When you open another chat or session while you speak, the words go to the one where you began.

## Who writes the words down

The sound goes only to your own computers. There is no cloud service for it.

| Where you are | Who writes the words down |
|---|---|
| The Eva app on a Mac, English | The Eva of that window, because she makes fewer mistakes. If she has no speech model, the Mac |
| The Eva app on a Mac, one other language that the Mac has | The Mac |
| The Eva app on a Mac, several languages, or one that the Mac does not have | The Eva of that window. If it has no speech model, the Mac writes down one of the languages |
| A browser on any computer | The Eva whose page is open |
| A phone, over an `https` address | The Eva whose page is open |

In a window that shows the Eva of another computer, that other computer writes the words down. If you gave an Eva the address of a speech server on yet another computer (`speech_url` in `eva.toml`), she sends the sound there. The end of the line names the computer. On a narrow screen, press the languages there to see it.

Which engine that is, and how to use your graphics card, is in [What writes down your speech](voice-engines.md).

The sound is held in memory until the words stand in the box. Eva writes it to no file and no log.

## Your languages

Press the languages at the end of the line to choose up to five. The choice is kept by the Eva you speak to.

Until you choose, Eva takes the languages that your browser or the app names, and the line asks **Which languages do you speak to Eva?** while you speak. Press it once, add the ones that are missing and take away the ones you do not speak. With fewer languages Eva takes one for the other less often. When you speak one that is not on the list, she may write down something else that only sounds like it.

With one language the words are quicker and surer. With several, the speech model decides for each part which of them you spoke. A Mac writes down one language at a time. When no speech model is there, the list says which one, and **Write down Swedish instead** changes to another. What you said so far is written down again in that language.

A Mac with macOS 26 or newer can get more languages from Apple, for example Swedish and Turkish. When you chose one language, or when there is no speech model, the list offers **Get Swedish for this Mac**.

Names are spelled the way you spell them. When you say the name of a project, an agent or a model and all its letters were understood, "demo forest" becomes `demo-forest` and "Eva D" becomes `eva-d`. No word is ever replaced by another one.

## English on a Mac with Apple's own chip

There Eva has a second speech model that hears only English, and hears it better, above all with noise around you. If English is your only language, it is the one that Eva gets. With several languages she gets it after the one for all languages, and you can speak in the meantime.

If you set speech up earlier, the line offers it once after you have spoken: "Eva hears English better with another speech model on" this Mac, 1.7 GB. Speak on, send, or press **Escape**, and the offer goes. It stays in the list of languages as **Hear English better**. How much better it is, with numbers, is in [What writes down your speech](voice-engines.md#how-fast-and-how-right-it-was).

## So that Eva hears you better

- Choose only the languages that you speak to her.
- Speak on as you would to a person. Eva takes about ten seconds in a row before she writes a piece down for good, because a whole sentence is easier to understand than half of one.
- Make a short pause before you go on in another language.
- Turn music with singing off. Eva cannot tell a singer from you, and writes the words of the song down too.
- Speak near the microphone. From across a room, about twice as many words were wrong in our recordings.
- Look at the names before you send. A name that Eva does not know, or that is no English word, is a common mistake.

## The first time

**On a Mac, in the app.** macOS asks whether Eva may use the microphone, and nothing else. On macOS 13 to 15 it asks a second question, about speech recognition, when the Mac writes the words down itself. macOS may mention Apple's servers there; Eva tells it to work on the Mac only. Nothing is asked before you press the microphone. The answers are also under **This computer** in Settings, and in System Settings under **Privacy & Security**.

**In a browser.** The browser asks for the microphone for this page.

**When there is no speech model yet**, the first press says what is missing and how big it is, and nothing is fetched before you press **Get it**:

<p align="center"><img alt="The line in the message box: Speaking needs a speech model on gpu-box: 584 MB, once. Get it" src="images/voice-setup.png" width="720"></p>

In the app on a Mac with macOS 26 or newer, a single language that Apple has is offered first: "Speaking needs Swedish from Apple on this Mac, once." macOS downloads it after **Get it**, and **Cancel** stops that. If it does not come, the line says so and offers the speech model, or another try.

The speech model is set up on the computer that Eva runs on. From another device the line says where to open Eva for it. If a speech server of your own runs by then, the next press listens at once.

## When it does not work

| What you see | What to do |
|---|---|
| No microphone in the box | The page has no speech model and none can be set up, or the address is not safe enough for a browser: it needs `https` or this computer. The microphone on the keyboard of a phone still works. |
| Your computer may be asking for permission. | Look for a question of macOS or of the browser. |
| Eva may not use the microphone. | **Open settings** opens the right page. Switch Eva on, then press the microphone again. |
| This page may not use the microphone. | Allow it in the address bar of the browser. |
| No microphone found. | Connect one, or choose one in the sound settings of your computer. |
| Another program is using the microphone. | Close that program, then **Try again**. |
| No sound arrives. | The microphone is switched off or the wrong one is chosen. |
| The words did not come. | The line says why. What you said is still there: **Try again** sends it once more. |
| Swedish did not come from Apple. | Check that the Mac is online, then **Try again**. Or press the language at the end of the line and choose another. |
| Nobody can write this down now. | Speech was there and is gone, for example because its server was stopped. What you said is kept for **Try again**. Or press the microphone to see what is missing. |
| The speech server at … does not answer. | That is the address in `speech_url`. Start the server there, then press the microphone again. |
| Your sign-in to this address may have ended. | Your Eva stands behind a sign-in of its own. Open its address in another tab, sign in, then **Try again**. |
| The address of this page is not the one that reaches Eva. | A proxy in front of Eva changes the `Host` header. Set it to pass the header on. |
| No words understood. | Check the languages at the end of the line, then **Try again**. |

When something goes wrong, nothing goes into the box or out of it by itself. What was already sure stays in the line. Sending, or leaving the chat, takes it along.

## What Eva does not do

She does not listen by herself, has no wake word and no key that works in other programs. She does not read answers aloud. In a terminal there is no microphone.

## English, Swedish and Turkish with TinyASR

On a host without a working speech engine, choose English, Swedish and Turkish together
and start speech setup on that computer. Eva downloads about 103 MiB of
[TinyASR models](https://github.com/dkaraush/tinyasr) and checks each file before using it.
The models live in the speech folder. The app does not download them to your phone.

When these packs are installed, choose any one of the three languages or let Eva
identify the language from your selection. Speak one language per recording.
The host writes the words when you stop. If a separate speech server is already
answering, it takes priority by default. To try TinyASR, open the language
menu by the microphone and turn on **Prefer TinyASR**. The choice appears
when the packs are installed and all selected languages are supported. It applies
to the next recording in this browser. You can turn it off in the same menu.
It leaves calls, video transcription and other browsers alone.

### Speak into a paired chat

Open the computer in the sidebar and start a chat or reopen a thread. Use
the microphone next to Send. In the desktop app the microphone is on the
computer in front of you. In hosted Eva the browser sends sound to the
host that serves the page. A paired computer receives the message as text
when you press Send. Stopping with the microphone leaves an editable draft.
Changing threads while you speak leaves the words with the original draft.
The same controls work in paired Work sessions.
