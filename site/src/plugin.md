# Kiln for Claude Code

Make 3D pictures and films from text on your own computer. You say what the film should show, and the agent writes the scenes, looks at small pictures, and renders an MP4.

The plugin connects the Kiln MCP server with its six tools and adds two skills:

- `kiln-video` takes an agent from your idea to a finished film: shot list, scenes, checks, previews, cut, titles, sound and a last look.
- `kiln` explains the tool itself: the scene file, the commands, and what to do when something looks wrong.

## Install

```sh
claude plugin install kiln --marketplace {{SITE}}/marketplace.json
```

This needs Claude Code 2.1.275 or newer.

## What you need

The `kiln` program, a Mac with Apple silicon, or Windows or Linux with an NVIDIA RTX card, Rust 1.99 or newer, and ffmpeg.

```sh
cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli
kiln doctor
```

The build takes about ten minutes. `kiln doctor` says what works and how to fix the rest.

## Try it

> Use Kiln to make a six second video. A table at a window with a bottle, a mug and a plant, morning sun, the camera goes slowly round it. First show me one small picture.

Kiln is free software (GPL-3.0-or-later) and alpha. Everything is rendered on your computer, and nothing is uploaded. Kiln goes online for two things: free models and textures from Poly Haven when a scene names them, and the models that `kiln ref` needs to measure a real video, 550 MB, once.

Guide: {{SITE}}/make-a-video-with-ai/
Code: https://github.com/conceptmates/kiln-3d
