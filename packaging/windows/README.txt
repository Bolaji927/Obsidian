OpenBoard for Windows (portable)
================================

Unzip this folder anywhere you can write to, such as Documents, the Desktop, or a USB stick, and run
OpenBoard.exe. Nothing is installed and no administrator rights are needed.

Everything the app keeps (your data file, settings, daily backups, and the offline copy of a server's
data) stays in the "OpenBoard Data" folder next to OpenBoard.exe. To move the app, move the whole
folder. To remove it, delete the folder. If you delete only "OpenBoard Data", the app keeps its data
in %APPDATA%\OpenBoard instead.

The first time you run it, Windows SmartScreen may say "Windows protected your PC", because the app
isn't signed. Click "More info", then "Run anyway". If your workplace blocks unsigned programs, ask
your IT department.

Sync with your OpenBoard server: Settings (Ctrl+,) > Sync. Enter the server's address and access
token, then Connect. The computer must be able to reach the server; for a server on your tailnet
that means Tailscale running on this computer. Behind a company proxy, the app uses Windows' proxy
settings (Settings > Network & internet > Proxy, including setup scripts), like a browser.

Data from the Linux or Mac app: export it there as JSON, then here use Settings > Data > Import.

OpenBoard is open source under the MIT License (LICENSE.txt). The JetBrains Mono font is under the
SIL Open Font License, the Lucide icons under the ISC License.
