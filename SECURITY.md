# Security policy

Kōrero is a Windows dictation and meeting-notes app that keeps audio and transcripts on your computer. If you find a security problem, please tell us privately first.

## Reporting a vulnerability

Use GitHub's private reporting: open the repository's **Security** tab and choose **Report a vulnerability** (https://github.com/nkeating-cmd/korero/security/advisories/new). Please do not open a public issue for a security problem.

Include what you found, the version (Settings → Help & about), and the steps to reproduce it. We aim to acknowledge a report within 5 working days (New Zealand time) and to tell you what we will do about it within 15 working days.

## Supported versions

Only the latest release on https://github.com/nkeating-cmd/korero/releases/latest receives fixes. Kōrero offers each new release in the app, so please update before reporting.

## What is in scope

- The Kōrero desktop app and its installer.
- The update channel (`latest.json` and the signed installers on GitHub Releases).
- Model and voice downloads that Kōrero makes on your behalf.

Third-party services you choose to connect (cloud AI clean-up providers such as OpenAI or Anthropic) are out of scope; report problems in those services to their owners.

## How Kōrero protects your data

- Speech recognition, speaker labels, voice reading and (with Ollama) AI clean-up run on your computer.
- Nothing is sent to a cloud service unless you choose a cloud AI provider and add its API key. A new install starts on the local provider.
- API keys are kept in the Windows Credential Manager, not in Kōrero's settings file.
- Updates are signed; Kōrero refuses an update whose signature does not match its key. [How the key is replaced](docs/UPDATE-KEY-ROTATION.md).
