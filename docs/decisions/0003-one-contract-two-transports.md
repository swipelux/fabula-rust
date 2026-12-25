# 3. One adapter contract, two transports

**Decided:** 2026-12-23

A built-in adapter is a Rust type. An outside adapter is a program that speaks JSON lines on stdin and stdout. Both implement
the same four operations and pass the same conformance suite.

**Why**
- People will want sources we will never write, in languages we do not use. A subprocess gives them that, and keeps a crash
  or a leak on their side.
- A container per run costs seconds of start and an engine to install. A process costs milliseconds.
- WebAssembly would isolate better, but most client libraries for the systems people use do not run in it today. The
  messages would be the same, so it can become a third transport.

**What it costs.** An outside adapter runs with the rights of the user who starts Fabula. It gets only its own source's config
and secrets, in its first message, and of our environment only what a program needs to start. That is separation, not a sandbox, and the docs say so.
