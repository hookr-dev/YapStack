### Changed
- **The Relay closes a change stream when the access token that opened it runs out.** Until now a stream stayed open until the device was removed or the connection ended. Apps reconnect by themselves, older ones included.
