# はじめに

OpenUT は、VIVE Hub の代わりに VIVE Ultimate Tracker を Windows の SteamVR で使うための非公式ソフトウェアです。HTC、VIVE、Valve とは関係がありません。

このページでは、クローズドベータ（`0.1.0-beta.1`）を受け取った方向けに、OpenUT の導入から初めての起動、VIVE Hub に戻す手順までを説明します。

> **ご注意**
> - 開発に使っていない **もう 1 台の PC での導入は、まだ確認中です**。
> - トラッカーのファームウェア更新は OpenUT では行いません。引き続き VIVE Hub を使います。

---

## 必要なもの

- **OS**: Windows（64 bit）
- **VR 環境**: SteamVR（インストール済みであること）
- **機器**: VIVE Ultimate Tracker、VIVE Wireless Dongle
- **VIVE Hub**: トラッカーのファームウェア更新や、OpenUT から VIVE Hub に戻すときに使います

OpenUT が動作確認しているファームウェアや SteamVR などのバージョンについては、配布ページの**リリースの説明を見てください**。

---

## ダウンロード

1. 案内された GitHub Releases のページを開きます。
2. `OpenUT-<バージョン>-windows-x64.zip`（例: `OpenUT-0.1.0-beta.1-windows-x64.zip`）をクリックしてダウンロードします。

> クローズドベータ版にはコード署名が付いていません。必要に応じて、同じリリースページにある `.sha256` ファイルを使ってダウンロードした zip を検証できます。

---

## 展開（解凍）

1. ダウンロードした `OpenUT-<バージョン>-windows-x64.zip` を右クリックします。
2. 「すべて展開...」を選びます。
3. 展開先のフォルダーを選び、「展開」を押します。
   - **展開先の注意**: `C:\Program Files` のように管理者権限が必要な場所ではなく、利用者のフォルダー（例: デスクトップや `ドキュメント` の中など）に展開してください。今後の更新時に新しいバージョンのフォルダーを隣に作成するためです。
4. 展開した中に `OpenUT-<バージョン>\` フォルダーができ、その中に `OpenUT.exe`、`openut\`、`licenses\`、`README.txt` が入っていることを確かめます。

---

## 初めての起動と SmartScreen / Smart App Control への対処

1. 展開した `OpenUT-<バージョン>\` フォルダーを開きます。
2. `OpenUT.exe` をダブルクリックして起動します。

### SmartScreen の警告が出た場合

クローズドベータ版にはコード署名が付いていないため、Windows の「Windows によって PC が保護されました」（SmartScreen）が表示されることがあります。

1. 警告画面の左側にある「詳細情報」をクリックします。
2. 右下に表示される「実行」をクリックします。

> 開発に使っていないもう 1 台の PC での SmartScreen の出方は、まだ確認中です。

### Smart App Control（スマート アプリ コントロール）でブロックされた場合

クローズドベータ版にはコード署名が付いていないため、Windows の Smart App Control によって `OpenUT.exe` の起動がブロックされることがあります。

- ブロックされた場合は、そのままでは起動できません。
- Smart App Control をオフにしたあとで再びオンに戻せるかどうかは、お使いの Windows の更新状況や設定条件によって異なります（以前は Windows の再インストールが必要とされていましたが、環境によっては再インストールせずに戻せる場合があります）。設定を変更する場合は、事前に [Microsoft 公式 FAQ（Smart App Control に関してよく寄せられる質問）](https://support.microsoft.com/ja-jp/windows/security/threat-malware-protection/smart-app-control-frequently-asked-questions) を確認してください。

> Smart App Control が有効な環境での OpenUT の実際の表示や起動の可否は、まだ確認中です。

### 起動時のドライバー登録と VIVE Hub の確認

初めて起動すると、OpenUT が自動で SteamVR のドライバー登録を行います。

1. メインウィンドウに `SteamVRにOpenUTを登録しました` と表示されることを確かめます。
   - SteamVR が起動中の場合は `SteamVRを起動し直すと、トラッカーが出ます` と表示されます。
   - `SteamVRにOpenUTを登録できませんでした` と表示された場合は、このページ末尾の「SteamVR ドライバーを手動で登録する」を行ってください。
2. VIVE Hub の SteamVR ドライバーが有効になっている場合は、`VIVE HubのSteamVRドライバーが有効です` というダイアログが表示されます。
   - 通常は `無効にする` を押してください。VIVE Hub を起動しても、SteamVR にトラッカーが二重に出なくなります（設定の `SteamVR` からいつでも元に戻せます）。
   - SteamVR が動いている状態で `無効にする` を押すと、`SteamVRを終了してから、もう一度押してください` と表示されます。SteamVR を終了してから、もう一度 `無効にする` を押してください。
   - 後で決めたい場合は `今はしない`、今後この確認を出したくない場合は `今後は聞かない` を押します。

---

## VIVE Hub との関係

- **OpenUT を使うあいだは、VIVE Hub を終了してください。** VIVE Hub が動いていると、OpenUT からトラッカーに命令を送れません。
- **ファームウェアの更新は VIVE Hub で行います。** OpenUT はトラッカーのファームウェアの書き換えを行いません。
- 起動時に `ファームウェア<バージョン>は、このバージョンのOpenUTで確かめていません` という通知が出た場合でも、動作は止まりません。対応状況はリリースの説明を見てください。

---

## VIVE Hub に戻す手順

VIVE Hub でファームウェアを更新したいときや、一時的に VIVE Hub を使いたいときは、次の手順で戻せます。

1. SteamVR が起動している場合は、終了します。
2. OpenUT のメインウィンドウ右上にある歯車アイコン（設定）を押します。
3. 左側のメニューから `SteamVR` を選び、`VIVE Hubのドライバー` の状態を確認します。
   - 状態が `無効` の場合: `VIVE Hubに戻す` を押し、状態が `有効` に変わったことを確かめます。
   - 状態がすでに `有効` の場合（初回起動時のダイアログで `今はしない` などを選んだ場合）: 操作は不要です。そのまま次の手順へ進みます。
4. OpenUT を終了します。
5. VIVE Hub を起動して使います。

> OpenUT のドライバー（`OpenUTのドライバー`）が `登録済み` のままでも、OpenUT を起動していなければトラッカーは二重に出ません。OpenUT を完全にやめたい場合は、[更新とアンインストール](update-and-uninstall.md) の「使うのをやめるとき」をご覧ください。

---

## （参考）SteamVR ドライバーを手動で登録する

自動登録に失敗し、`SteamVRにOpenUTを登録できませんでした` の横にある `手順を開く` からこのページを開いた場合は、次の手順で手動登録を行います。

1. SteamVR と OpenUT を終了します。
2. スタートメニューから「PowerShell」を開きます。
3. 次のコマンドの `<SteamVR のフォルダー>` と `<OpenUT.exe のフォルダー>` を実際の場所に置き換えて実行します。

```powershell
& "<SteamVR のフォルダー>\bin\win64\vrpathreg.exe" adddriver "<OpenUT.exe のフォルダー>\openut"
```

（例: SteamVR が `C:\Program Files (x86)\Steam\steamapps\common\SteamVR` にあり、OpenUT が `C:\Users\<ユーザー名>\Desktop\OpenUT-0.1.0-beta.1` にある場合）

```powershell
& "C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrpathreg.exe" adddriver "C:\Users\<ユーザー名>\Desktop\OpenUT-0.1.0-beta.1\openut"
```

4. OpenUT をもう一度起動し、歯車アイコン（設定）→ `SteamVR` で `OpenUTのドライバー` が `登録済み` になっていることを確かめます。
