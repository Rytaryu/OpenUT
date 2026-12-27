日本語 | [English](en/steamvr-driver.md)

# SteamVR のドライバーを手動で直す

自動での登録・解除や、VIVE Hub のドライバーの切り替えがうまくいかなかったときに直す手順です。
必要な節の手順を上から順に進めてください。

---

## OpenUT のドライバーを登録する

メインウィンドウに `SteamVRにOpenUTを登録できませんでした` と表示され、`手順を開く` からこのページを開いた場合は、まず OpenUT の設定画面から登録を試してください。

### 設定画面から登録する

1. OpenUT のメインウィンドウ右上にある歯車アイコン（設定）を押します。
2. 左側のメニューから `SteamVR` を選びます。
3. `OpenUTのドライバー` の行を確認し、`未登録` の横にある `登録` を押します。
4. 状態が `登録済み` に変わったことを確かめます。
   - `SteamVRを再起動すると切り替わります` と表示された場合は、SteamVR を再起動します。
   - `SteamVRが見つかりません` と表示されている場合や、`登録できませんでした` と表示された場合、または OpenUT の設定画面から操作できない場合は、次の「手動で登録する」に進んでください。

### 手動で登録する

設定画面からの登録が失敗する場合や、OpenUT の設定画面を利用できない場合は、PowerShell で手動登録を行います。

1. SteamVR と OpenUT を終了します。
2. スタートメニューから「PowerShell」を開きます。
3. 次のコマンドの `<SteamVR のフォルダー>` と `<OpenUT のインストール先>` を実際の場所に置き換えて実行します。

```powershell
& "<SteamVR のフォルダー>\bin\win64\vrpathreg.exe" adddriver "<OpenUT のインストール先>\openut"
```

（例: SteamVR が `C:\Program Files (x86)\Steam\steamapps\common\SteamVR` にあり、OpenUT が既定の `%LOCALAPPDATA%\Programs\OpenUT` にインストールされている場合）

```powershell
& "C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrpathreg.exe" adddriver "$env:LOCALAPPDATA\Programs\OpenUT\openut"
```

4. OpenUT をもう一度起動し、歯車アイコン（設定）→ `SteamVR` で `OpenUTのドライバー` が `登録済み` になっていることを確かめます。

---

## OpenUT のドライバーの登録を手動で外す

アンインストールのあとに `SteamVR に残った OpenUT の登録を、次のページの手順で外してください。` と表示された場合は、次の手順で登録を外します。

1. SteamVR（および OpenUT が残っていれば OpenUT）を終了します。
2. スタートメニューから「PowerShell」を開きます。
3. 次のコマンドの `<SteamVR のフォルダー>` と `<OpenUT のインストール先>` を実際の場所に置き換えて実行します。

```powershell
& "<SteamVR のフォルダー>\bin\win64\vrpathreg.exe" removedriver "<OpenUT のインストール先>\openut"
```

（例: SteamVR が `C:\Program Files (x86)\Steam\steamapps\common\SteamVR` にあり、OpenUT が既定の `%LOCALAPPDATA%\Programs\OpenUT` にインストールされていた場合）

```powershell
& "C:\Program Files (x86)\Steam\steamapps\common\SteamVR\bin\win64\vrpathreg.exe" removedriver "$env:LOCALAPPDATA\Programs\OpenUT\openut"
```

---

## VIVE Hub の SteamVR ドライバーを手動で有効に戻す

アンインストールのあとに `VIVE Hub の SteamVR ドライバーを、次のページの手順で有効に戻してください。` と表示された場合は、次の手順で設定を戻します。

1. SteamVR を終了します。
2. エクスプローラーのアドレスバーに `%LOCALAPPDATA%\openvr` と貼り付けて `Enter` キーを押します。
3. フォルダーの中にある `openvrpaths.vrpath` をメモ帳で開きます。
4. `"config"` の項目に書かれているフォルダーの場所を確認します（通常は `C:\Program Files (x86)\Steam\config` です）。
5. 確認したフォルダーをエクスプローラーで開き、中の `steamvr.vrsettings` をコピーして同じフォルダーなどに控え（バックアップ）を作ります。
6. `steamvr.vrsettings` をメモ帳で開き、`"driver_vive_ultimate_tracker"` の中にある `"enable": false` を探します。
7. `"enable": false` を `"enable": true` に書き換えて保存します。

> 戻したあとで OpenUT の設定やデータをすべて消したい場合は、[更新とアンインストール](update-and-uninstall.md#設定とデータの場所) を参考にフォルダーを削除してください。

---

## 登録と VIVE Hub のドライバーの状態を確認する

アンインストールのあとに `SteamVR への OpenUT の登録と、VIVE Hub の SteamVR ドライバーを、次のページの手順で確認してください。` と表示された場合は、次の手順で両方を確認します。

1. SteamVR を終了します。
2. エクスプローラーのアドレスバーに `%LOCALAPPDATA%\openvr` と貼り付けて `Enter` キーを押します。
3. `openvrpaths.vrpath` をメモ帳で開きます。
4. `"external_drivers"` の中に、末尾が `\openut` の行（例: `...\Programs\OpenUT\openut`）が残っていないかを確認します。
   - 残っていた場合は、上の「[OpenUT のドライバーの登録を手動で外す](#openut-のドライバーの登録を手動で外す)」の手順で外してください。
5. 同じ `openvrpaths.vrpath` の `"config"` に書かれているフォルダーを開き、中の `steamvr.vrsettings` をメモ帳で開きます。
6. `"driver_vive_ultimate_tracker"` の中に `"enable": false` が書かれていないかを確認します。
   - `"enable": false` になっており、VIVE Hub を使う場合は、上の「[VIVE Hub の SteamVR ドライバーを手動で有効に戻す](#vive-hub-の-steamvr-ドライバーを手動で有効に戻す)」の手順で有効に戻してください。
