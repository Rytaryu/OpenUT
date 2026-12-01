# ドキュメント担当の起動スクリプト

Windows のタスク スケジューラが 30 分ごとに GitHub を確認します。Rytaryu が立てた未着手の Issue・PR に `role:docs` が付いているときだけ、古い順に最大 2 件を Antigravity CLI に渡します。同じ番号の起動は直近 24 時間に 3 回までです。`main` に `docs/project/PAUSED` があるあいだは待機します。

| ファイル | 用途 |
|---|---|
| `login.ps1` | 専用の GitHub App にデバイス フローでサインインします。 |
| `docs-runner.ps1` | GitHub を確認し、対象があるときに `agy` を 1 回起動します。 |
| `DocsChildProcess.cs` | Windows のジョブで Git と `agy` を起動し、子孫プロセスまで終了を待ちます。 |
| `prompt.txt` | `agy` にドキュメント担当の手順書を案内します。 |
| `common.ps1` | 両スクリプトで認証と保存先の処理を共有します。 |

## 1. 専用の GitHub App を作る（約 5 分）

1. [GitHub App の作成画面](https://github.com/settings/apps/new)を開きます。名前を `openut-docs` などとし、Homepage URL を `https://github.com/Rytaryu/OpenUT` にします。
2. `Enable Device Flow` をオンにします。`Expire user authorization tokens` はオンのままにし、Webhook の `Active` をオフにします。
3. Repository permissions の `Contents`、`Issues`、`Pull requests` を `Read and write` にします。`Only on this account` を選んで作成します。
4. アプリの設定画面で `App ID`（数字）と `Client ID` を控えます。
5. `Install App` で自分のアカウントを選び、`Only select repositories` で `Rytaryu/OpenUT` だけに入れます。

## 2. スクリプトと設定ファイルを置く（約 10 分）

1. このフォルダーが `main` に入ったら、`login.ps1`、`docs-runner.ps1`、`DocsChildProcess.cs`、`prompt.txt`、`common.ps1` を `C:\OpenUT-docs\runner` にコピーします。更新するときも、確認した版をこの場所にコピーします。
2. Windows 10 以降の Windows PowerShell 5.1 で `git --version` と `gh --version` を確認します。GitHub CLI がなければ `winget install --id GitHub.cli` で入れ、PowerShell を開き直します。
3. Antigravity CLI 1.5.8 以降を入れ、`agy` を開いて Google のアカウントでサインインします。`agy models` の一覧から Gemini 4 Hydrogen の識別子を控えます。
4. 例の数字を `App ID` に、文字列をモデルの識別子に替え、設定ファイルを作ります。`agy` が PATH にない場合は、`agyPath` に `agy.exe` の絶対パスを指定します。

   ```powershell
   $state = Join-Path $env:LOCALAPPDATA 'OpenUT-docs'
   New-Item -ItemType Directory -Force $state | Out-Null
   @{ appId = 123456; model = '<モデルの識別子>' } | ConvertTo-Json |
       Set-Content (Join-Path $state 'config.json') -Encoding UTF8
   ```

## 3. サインインして許可を設定する（約 10 分）

1. `<Client ID>` を控えた値に替えて実行します。表示された GitHub のページでデバイス コードを使い、Rytaryu のアカウントを承認します。アクセストークンと更新トークンは Windows の利用者ごとの暗号化で保存します。

   ```powershell
   powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\OpenUT-docs\runner\login.ps1 -ClientId '<Client ID>'
   ```

2. `%USERPROFILE%\.gemini\antigravity-cli\settings.json` を開き、次の設定例を使います。CLI 1.5.8 以降の Windows ではコマンド行全体を照合します。`git` や `gh` 全体を許すルールがあれば用途ごとに見直します。`deny` と `ask` が `allow` より先に適用されるため、範囲の広い `ask` と重なる操作はヘッドレスで承認されません。

   ```json
   {
     "toolPermission": "request-review",
     "permissions": {
       "allow": [
         "command(regex:^git (status( --short)?|diff( --check| --cached)?|log -n [0-9]+|branch --show-current)$)",
         "command(regex:^git fetch origin (main|docs/[A-Za-z0-9][A-Za-z0-9/_-]*)$)",
         "command(regex:^git switch( -c)? docs/[A-Za-z0-9][A-Za-z0-9/_-]*$)",
         "command(regex:^git add -- (README[.]md|docs/guide(/[A-Za-z0-9][A-Za-z0-9_.-]*)*)( (README[.]md|docs/guide(/[A-Za-z0-9][A-Za-z0-9_.-]*)*))*$)",
         "command(regex:^git commit -F openut-docs-message[.]txt$)",
         "command(regex:^git push( -u)? origin (HEAD:refs/heads/)?docs/[A-Za-z0-9][A-Za-z0-9/_-]*$)",
         "command(regex:^gh api --method GET repos/Rytaryu/OpenUT/(issues|pulls)(/[0-9]+(/(comments|labels|reviews|files|commits))?)?( --paginate)?$)",
         "command(regex:^gh api --method POST repos/Rytaryu/OpenUT/(issues|pulls|issues/[0-9]+/(comments|labels)) --input openut-docs-payload[.]json$)",
         "command(regex:^gh api --method PATCH repos/Rytaryu/OpenUT/issues/comments/[0-9]+ --input openut-docs-payload[.]json$)",
         "command(regex:^gh api --method DELETE repos/Rytaryu/OpenUT/issues/[0-9]+/labels/role:docs$)"
       ],
       "deny": ["mcp(*)"]
     }
   }
   ```

   `openut-docs-message.txt` と `openut-docs-payload.json` は作業用の複製に置く一時ファイルです。`PATCH` は、着手を取り下げるときに自分の着手コメントへ「手を引きました」を追記するために使います。コミットに入れるのは担当範囲の `README.md` と `docs/guide/` です。許可を追加するときも、レポジトリと操作を絞ります。

   [Antigravity CLI の許可ルール](https://antigravity.google/docs/permissions/) · [ヘッドレス実行の仕様](https://antigravity.google/docs/cli/headless/)

## 4. 確認してタスクを登録する（約 5 分）

1. 次のコマンドで認証と停止状態を確認します。`-DryRun` は対象を選ぶところまで実行します。

   ```powershell
   powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File C:\OpenUT-docs\runner\docs-runner.ps1 -DryRun
   ```

2. ドライランの結果を確かめたら、同じ Windows 利用者でタスクを登録します。ログオン中に 30 分ごとに実行します。

   ```powershell
   schtasks.exe /Create /TN 'OpenUT docs runner' /SC MINUTE /MO 30 /IT /TR 'powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\OpenUT-docs\runner\docs-runner.ps1'
   ```

3. `%LOCALAPPDATA%\OpenUT-docs\logs` で対象番号と起動結果を確かめます。`agy` が終了コード 0 を返した場合も、対象に専用 GitHub App から新しいコメントが付いたことを確認します。

## 止め方

レポジトリ側で一時停止するには、`main` に `docs/project/PAUSED` を置きます。PC 側の定期実行を無効にするには次を実行します。

```powershell
schtasks.exe /Change /TN 'OpenUT docs runner' /DISABLE
```

## テスト

Windows PowerShell 5.1 で、代替コマンドと偽の GitHub を使って確認します。Windows の CI では `bash .github/scripts/verify.sh` から実行します。
