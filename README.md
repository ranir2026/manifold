<img src="src-tauri/icons/128x128.png" width="88" alt="Manifold logo">

# Manifold

Manifold is a Windows terminal for people who run a lot of Claude Code sessions at once. I wanted one window where I could see what every session was doing and which one was waiting on me, so I built it with Claude.

## What it does

- Splits into panes and tabs, with workspaces in a sidebar that show the git branch, folder and open ports.
- Lets you know when Claude finishes or needs an answer.
- Keeps your past Claude sessions in the sidebar with readable titles. Click one to pick up where you left off.
- Shows one line per subagent above the chat, so you can tell what each is working on.
- Lets Claude open panes by itself for things worth watching, like a dev server or a long build. Panes nobody is using get tucked away.
- Has browser panes that you or a script can control.
- Brings your layout and sessions back after a restart.

New Claude sessions also connect to Remote Control, which means you can use them from the Claude phone app. This is on by default and stores those chats with Anthropic while they're connected. To turn it off, set `phoneAccess` to `false` under `automation` in the settings.

## Installing it

There's no download yet, so you'll need to build it. I've only used it on Windows 11. You need Rust, Node.js, Git for Windows and Claude Code, then run this in Git Bash.

```bash
npm install
npm run build
bash scripts/cargo.sh build --workspace --release
bash scripts/package.sh
```

After that, Manifold is in your Start menu. If Smart App Control is on, it may block a fresh build. The build script retries a few times, but it doesn't always get through.

## Using it

Open a terminal and run `claude` like you normally would. There's nothing to set up, and your own Claude settings aren't touched.

`Ctrl+Shift+D` splits to the right, `Ctrl+Shift+E` splits down, and `Ctrl+Shift+P` lists everything else. `Ctrl+,` opens the settings file. Inside Manifold you can also script the window with the `mfld` command, and `mfld help` shows what it can do.

## Credits and license

Manifold is based on [cmux](https://github.com/manaflow-ai/cmux) by Manaflow, which is a Mac app. This is a separate project and isn't affiliated with them. It's released under the GPL, version 3 or later, and the full text is in [LICENSE](LICENSE).
