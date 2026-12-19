# Privacy policy

AgentDesk is self-hosted remote support software. This program will not
transfer any information to other networked systems unless specifically
requested by the user or the person installing or operating it.

## What is sent, and where

- **AgentDesk server.** The desktop client, QuickSupport, the Windows host and
  the Linux agent connect only to the AgentDesk server the operator configures
  (by default the one the installer was downloaded from). They send the device
  ID, name, operating system, version and online status so the device can be
  reached, and, only while a session is open, the screen, input and files that
  the people in that session choose to share. Sessions are end-to-end encrypted
  between the two devices.
- **Connection diagnostics.** The same devices send that server technical records
  of each session: frame rates, delay, frozen-image time, connection type,
  errors and disconnection reasons. They never include the screen, input, chat
  or files, and the server deletes them after 14 days.
- **Updates.** The client asks that same server whether a newer version exists.
  Updates are verified with a signature before they are installed.
- **AI assistant (optional).** It is off until an operator enters an API key
  for an AI provider (for example OpenAI). When it is on, the text the
  technician writes to the assistant, and the command output they choose to
  include, are sent to that provider and are subject to its privacy policy.

No usage analytics or advertising data are collected, and nothing is sent to
the AgentDesk authors.

## Your choices

- QuickSupport only accepts a session after the local user allows it, and
  closing it ends all access.
- The unattended host and the Linux agent are installed only on purpose, by an
  administrator, and can be removed with "Uninstall" in the client (Windows)
  or `sudo agentdesk-agent uninstall` (Linux).
- The AI assistant can be left off, or turned off at any time in Settings.

Questions: open an issue in this repository.
