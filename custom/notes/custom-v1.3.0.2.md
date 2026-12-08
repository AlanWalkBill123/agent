Windows agent **1.3.0.2**, built on the official agent **monitor-probe/agent v1.3.0**. Draft for review; not released.

## What changed

- **Optional exposure collection** for the hub's 暴露面监控 (from hub `v1.6.0-custom.8`). Off by default. An Administrator on the machine switches it on with `monitor-agent.exe install --exposure on`; the hub cannot. Every 15 minutes the service reports the machine's listening TCP and bound UDP endpoints (address, port, socket count) from the IP Helper tables. No process names, PIDs, users or command lines are reported, and no process is opened.
- The service account, its privileges (`SeChangeNotifyPrivilege` only), the file permissions and the installer are unchanged.
- The agent sends exposure messages only to a hub that announces it reads them.
- `monitor-agent.exe exposure-check` prints one collection without sending it; `status` shows whether collection is on.

Upgrade with the hub's Windows upgrade command once the hub bundles this version. The setting is kept across upgrades.
