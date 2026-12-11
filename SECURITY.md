# Security Policy

## Supported Versions

Only the latest Millivolt release gets security fixes. Pre-releases (0.x) are not supported.

## Reporting a Vulnerability

Please report security issues privately through GitHub: open the repository's **Security** tab and choose **Report a vulnerability**. Do not open a public issue for a security problem.

Include what you found, the Millivolt version, and steps to reproduce it if you can. You can expect a first reply within a week. Once a fix is released, the advisory is published with credit to you, unless you prefer to stay anonymous.

## Scope

Millivolt runs a Windows service as `SYSTEM` and installs third-party components, so these areas matter most:

- **The hardware service** (`millivolt-hw-service`): its named pipe, request validation, and the files it runs or installs.
- **Component updates**: the signed components manifest, download checks and installation of the undervolt tool, PawnIO, Intel PresentMon and Millivolt itself.
- **The loopback API**: the local WebSocket server the desktop app runs for the Stream Deck plugin.
- **The installer and uninstaller**: folder permissions and service registration.

Bugs in the third-party components themselves (simple-nvidia-undervolt, PawnIO, Intel PresentMon) belong with their own projects. If one of them affects Millivolt, you are welcome to tell us as well.

## What Millivolt Is Designed to Avoid

Millivolt is designed to avoid known anti-cheat triggers: no injection, no hooks, no vulnerable drivers. A report showing that Millivolt injects into, hooks or reads the memory of another process is treated as a security issue.
