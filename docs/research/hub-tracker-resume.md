# VIVE Hub のトラッカー再接続ログ

[ログ書式の一覧](hub-log-format.md)の `TrackerAdded` には、`OETServer::AddTrackerCB` の次の 2 種類の行が対応します。N はトラッカー番号、V は接続方式の値です。

| 接続 | ログ本文 |
|---|---|
| 新規接続 | `Add new tracker: (N), connection type: V` |
| 再接続 | `Found old tracker instance, resume it. ID: N, connection type: V` |

USB 接続では、再接続のあとに `Found old tracker reconnected via usb` が続くことがあります。ログ監視は再接続の行からトラッカー番号を読み、USB 接続の補足行は行数だけを数えます。
