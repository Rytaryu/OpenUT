# クローズドベータの配布と更新

Issue #582 の設計。クローズドベータ（最初のリリース。#396）で、オーナーの知り合いが、PM の助けなしに、配布物を入れて使い、更新を知り、困ったら報告できるようにする。方針は PM の `docs/product/RELEASE.md`（PR #581。この設計を書いた時点では main に入っていない。この文書の「`RELEASE.md` の N 章」は、PR #581 の版 `4e856db` の章）。**最初は要るものだけにし、あとから足せる形にする**（オーナーの指示。2026-12-05）。

- **根拠**: `RELEASE.md`、PRD の W-13・L-1〜L-5・R-10、D-11・D-13・D-45・D-46・D-96・D-97・D-174、`walkthrough.md` の 1.8・3.1、`mvp-integrated.md` の 1 章・2.9.4.4、`k4-tracking.md` の 6.1、`settings-power.md` の 2 章、`m2-dongle-reader.md` の 8.4.2、いまの main（`9bcdaf2`）のコード（`src/main.rs`、`src/cli.rs`、`src/driver_reg.rs`、`src/paths.rs`、`src/config.rs`、`src/autostart.rs`、`src/restart.rs`、`src/run.rs`、`src/run/recording.rs`、`src/run/trial_scope.rs`、`src/ui/desktop.rs`、`src/ui/desktop/trial.rs`、`src/ui/desktop/console.rs`、`.github/workflows/build.yml`、`.github/scripts/trial-package.sh`）。外の仕組みの条件は、公式の文書で確かめた（2026-12-05 に読んだ。出どころは 12 章）。
- **変えないこと**: 実機に送る命令を足さない。区分も、送る時点も変えない（D-13）。通常のビルドの既定で送る命令が増えるのは、確かめた命令を通常のビルドへ移す PR（`RELEASE.md` の 8 章の 3。オーナーの了承のあと。`commands.md` の 7 章）だけで、この設計の項目では増えない（1.3）。利用者の情報を外へ送らない。外へつなぐのは、4 章の GitHub への問い合わせだけ。試し用の印の検査（D-45）は、リリースにも引き継ぐ（6.4）。

| 章 | 決めること | 実装の項目（`implementation-plan.md` の 25 章） |
|---|---|---|
| 1 | ふつうの起動 | REL-2 |
| 2 | SteamVR のドライバー（初めての起動） | REL-3 |
| 3 | バージョン | REL-1 |
| 4 | 更新の確かめ | REL-4 |
| 5 | 報告の束 | REL-5 |
| 6 | リリースの仕組み（`release.yml`） | REL-7 |
| 7 | 確かめた組み合わせの知らせ | REL-6 |
| 8 | 設定とデータの持ち越し | REL-2〜REL-6 |
| 9 | UI/UX デザインへの問い（#583 に足すもの） | — |
| 10 | `RELEASE.md` と食い違う所（PM に戻す） | — |

## 1. ふつうの起動（`RELEASE.md` の 3 章）

### 1.1 いまの形

| 起動 | 通常のビルド | 試し用のビルド |
|---|---|---|
| 引数なし | ログ監視のメインウィンドウとトレイ（VIVE Hub のログを読む。ドングルは開かない。`src/ui/desktop.rs` の `run`） | 同じ |
| `--autostart` | 同じものを、トレイだけで | 同じ |
| `run` | コンソールだけで動く。ドングルを読み、SteamVR に姿勢を渡し、キャリブレーションを動かす。命令は送らない（K4 の列は影の動き。`src/run.rs` の `start_internal`） | 同じ |
| `run --try MVP` など | 「この版には、確かめる前の命令が入っていないため…」で終わる | 統合版のメインウィンドウ（`src/ui/desktop/trial.rs`）。コンソールも残る |

- 実行ファイルは、コンソールのサブシステムで組み立てている。引数なしの起動だけ、始めに `FreeConsole` でコンソールを外す（`src/ui/desktop/console.rs`）。エクスプローラーから開くと、コンソールのウィンドウが一瞬出る見込み（既定のターミナルが Windows Terminal のときの見え方は未確認）。
- Windows の起動時の起動の登録は `"<実行ファイル>" --autostart`（`src/autostart.rs`）。試し用のビルドの設定から登録しても同じ値で、サインインのときにはログ監視の形が始まる。

### 1.2 起動の形

**引数なしで開くと、統合版のメインウィンドウが出る。** 統合版は、試し用のビルドの `run --try MVP` と同じ画面と流れで動き、使える操作の範囲（1.3）だけが違う。

| 起動 | 通常のビルド | 試し用のビルド |
|---|---|---|
| 引数なし（`OpenUT.exe`） | **統合版**。範囲は、通常の範囲（1.3） | 統合版。範囲は、通常の範囲だけ（`--try` がなければ、確かめる前の命令を組み立てない。D-45） |
| `--autostart` | 統合版を、トレイだけで始める（1.5） | 同じ |
| `--try <名前>` | いまの `run --try` と同じ文で終わる | 統合版。範囲は、通常の範囲と `<名前>` の範囲の和（`mvp-integrated.md` の 1.2） |
| `--record` | 統合版で、ドングルの記録を取る（いまの `run --record` と同じ） | 同じ |
| `--config <ファイル>` | 統合版で、その設定のファイルを使う | 同じ |
| `--log-watch` | **ログ監視だけの形**（いまの引数なしの起動。1.6） | 同じ |
| `run …` | いまのまま（コンソールの形。開発用） | `run --try <名前>` は、引数なしの形に `--try <名前>` を付けたのと同じ（いまのまま） |
| ほかのサブコマンド（`driver`、`anonymize`、`replay` など） | いまのまま（開発用。1.4） | 同じ |

- 統合版の引数 `--autostart`・`--try`・`--record`・`--config` は、それぞれ 1 回まで、どの順でも受ける。`--log-watch` は、ほかと並べない。知らない引数は、いまのとおり、使い方を出して誤りで終わる（通常のビルドでは、いまの `show_early_error` のダイアログ）。
- `run --try MVP` は残す（#376 の手順と、これまでの記録が使っているため）。
- **起動し直し**（`mvp-integrated.md` の 2.9.4.4 の (6)。`src/restart.rs`）は、起動のときの引数をそのまま渡すので、変えなくてよい。引数なしで起動した OpenUT は、引数なしで起動し直す。
- 2 つ目の統合版を開いたときは、いまのまま（トラッカーの名前の表のロックで、「別の OpenUT がトラッカーの名前の表を使っています。…」を出して終わる。`src/paths.rs`）。先に開いている OpenUT を前に出す形は、作らない（あとで足せる）。

### 1.3 範囲（通常のビルドで使える操作）と、確かめた命令を移す PR との順番

- 統合版が組み立てる操作（トラッキング、ペアリング、セットアップ、電源の操作）のうち、**その操作の命令がすべて通常のビルドに入っているもの**（`openut-command` の `unverified/` の外で組み立てるもの）を、**通常の範囲**と呼ぶ。通常の範囲は、ビルドで決まる。設定のファイルと引数では広げられない。
- 通常の範囲は、`--try` の範囲の表（`src/run/trial_scope.rs` の `TRIALS`）と同じ所に、名前のない 1 行として置く。**確かめた命令を通常のビルドへ移す PR**（`RELEASE.md` の 8 章の 3。`commands.md` の 7 章）が、組み立てる関数を `unverified/` の外へ移すのと同じ PR で、この行に操作を足す。照合のテスト（`crates/openut-command/tests/design_guard.rs` に足す）: 通常の範囲の操作の命令の ID は、どれも `unverified/` の外で組み立てられ、`commands.md` の「確かさ」にオーナーの確認の記録がある。
- **この設計の実装（REL-2）は、移す PR より先に入ってよい。** そのあいだの通常の範囲は空で、統合版は、いまの `openut run` と同じく、読むだけで動く（ドングルを読み、SteamVR に姿勢を渡し、キャリブレーションを動かす。命令は送らない）。VIVE Hub のサーバーが動いていなければ、トラッカーはつながらない。この形は、移す PR が入るまでの開発の途中だけで、利用者には配らない（`RELEASE.md` の 1 章の 2）。
- **範囲にない操作の入口**: 試し用のビルドでは、いまのまま出し、押すと `--try MVP` の理由を出す（`mvp-integrated.md` の 1.6）。**通常のビルドでは、出さない**（利用者は `--try` を使えないので、案内しても次にすることがない）。
- 移す PR の順は、`RELEASE.md` の 8 章の 3 の案のまま（トラッキング・ペアリング・電源の操作を先に。セットアップは、セットアップが実機で通ってから別の PR）。どちらも REL-2 の前でもあとでもよい。
- **リリースで確かめる**: `--version` の出力に、通常の範囲を 1 行で出す（3.3）。`release.yml` は、それを下書きのリリースの説明に写す（6.5）。オーナーは、公開の前に、そこで操作がそろっているかを見る。

### 1.4 コンソール

- **通常のビルドは、Windows の GUI のサブシステムで組み立てる**（`src/main.rs` の先頭に `#![cfg_attr(all(windows, not(feature = "unverified-commands")), windows_subsystem = "windows")]`）。エクスプローラーから開いても、コンソールのウィンドウは出ない。通常のビルドでは `FreeConsole` が要らなくなる。
- **試し用のビルドは、いまのまま、コンソールのサブシステム。** 試し用の印と許した命令の一覧をコンソールに出す決まり（`mvp-integrated.md` の 1.2。D-45）と、#376 の手順（コンソールの出力、Ctrl+C）を変えないため。ログ監視の形（`--log-watch`）だけ、いまのまま `FreeConsole` を呼ぶ。
- **通常のビルドのサブコマンド**（`--version`、`driver`、開発用の道具）: GUI のサブシステムのプログラムには、コンソールがつかない。そこで、サブコマンドのとき（`dispatch` に入ったとき）だけ、起動したコンソールにつなぐ（`AttachConsole(ATTACH_PARENT_PROCESS)`。`windows-sys` の `Win32_System_Console`。いまの `FreeConsole` と同じく、`#[allow(unsafe_code)]` の関数 1 つに閉じる。理由と範囲を実装の PR に書く。AGENTS.md）。つなげなかったとき（エクスプローラーから開いた、出力をファイルにつないだ、など）は、そのまま進む。
  - コマンドプロンプトと PowerShell は、GUI のサブシステムのプログラムの終わりを待たないので、出力はプロンプトのあとに出る見込み（未確認。11 章の 2）。終わりを待つ形が要るときは、`start /wait`（コマンドプロンプト）か `Start-Process -Wait`（PowerShell）。開発の道具は、ふだん試し用のビルドで使えばよい。
  - 出力をパイプかファイルにつないだとき（`OpenUT.exe --version | more`、`> v.txt`）は、そこに書く見込み（つないだ先は、起動のときに渡される。未確認）。`release.yml` の検査（6.4）は、パイプで読む。読めなければ、PowerShell の `Start-Process -Wait -RedirectStandardOutput` で読む。

### 1.5 Windows の起動時の起動（D-96）

- 登録する値は、いまのまま（`"<実行ファイル>" --autostart`）。前の版で登録した利用者も、そのまま統合版で起動する。
- `--autostart` の統合版は、メインウィンドウを出さずに、トレイだけで始める（ログ監視の形の `--autostart` と同じ）。そのあとの動き（ドングルを開く、起こす並び〔`mvp-integrated.md` の 2.9〕、つながったトラッカーのトラッキングの開始）は、手で開いたときと同じ。**送る命令と送る時点の決まりは変わらない**。起動のときに送る命令（通常の範囲に入ったもの）が、Windows にサインインしたときにも出るようになる（利用者が設定で入れたときだけ。既定は切）。PM に知らせる（10 章の 6）。
- ログ監視の形を Windows の起動時に始める形は、作らない（ベータの利用者は VIVE Hub を使わないため）。要るようになったら、設定で起動の形を選ぶ行を足す。
- いまの決まりのまま: 既定は切。登録の書き直し（登録の場所が違えば直す）は、通常のビルドを手で開いたときだけ。新しい版のフォルダーの `OpenUT.exe` を開けば、登録が新しい場所に直る（6.3 のとおり、版ごとにフォルダーが分かれる）。

### 1.6 ログ監視だけの形

- `--log-watch` で、いまの引数なしの起動（`src/ui/desktop.rs` の `run`）を開く。中身は変えない。VIVE Hub と並べて使う人と、開発のため。
- 設定の画面での切り替えは作らない。利用者向けの文書では案内しない（`RELEASE.md` の 3 章「設定か引数で選ぶ形に下げる」のうち、引数だけにした。10 章の 7）。

### 1.7 既定の設定

ふつうの起動の既定は、いまの `config.toml` の既定のまま（設定のファイルがなくても動く。`src/config.rs`）。

| 項目 | 既定 | 根拠 |
|---|---|---|
| 速度を SteamVR に渡す（`[bridge] send_velocity`） | 渡す | いまの既定。`walkthrough.md` の 1.6 |
| 角速度（`[bridge] angular_velocity`） | 渡さない（`off`） | いまの既定 |
| ドングルの記録 | 取らない（`--record` か、5.5 の `次の起動で記録を残す` のときだけ） | `RELEASE.md` の 3 章 |
| 通知 | VR の中、デスクトップとも出す | `settings-power.md` の 2.1 |
| 更新の確かめ | する（`[update] check`。4.6） | `RELEASE.md` の 5 章 |
| VIVE Hub のドライバーを切るかを聞く | 聞く（`[steamvr] ask_hub_off`。2.3） | `RELEASE.md` の 3 章 |
| Windows の起動時の起動 | しない | D-96 |

## 2. SteamVR のドライバー（初めての起動。`RELEASE.md` の 3 章）

### 2.1 起動のたびに見ること

統合版は、起動のたびに（引数なしの形と `--autostart`。`run` と `--log-watch` では見ない）、SteamVR の登録（`%LOCALAPPDATA%\openvr\openvrpaths.vrpath`）を読む。「初めての起動」を覚えておく印は持たず、毎回、いまの状態から決める（置き場所を動かしたとき、SteamVR をあとから入れたとき、VIVE Hub の更新でドライバーが戻ったときも、同じ決まりで直るように）。

することを決めるのは、入出力のない関数 1 つ。入力: `external_drivers` の並び、それぞれのフォルダーの `driver.vrdrivermanifest` の `name`（読めたものだけ）、実行ファイルの隣の `openut` フォルダーの場所、VIVE Hub のドライバーの状態（いまの `HubDriver` の `status` が読む値）、設定の `[steamvr] ask_hub_off`。出力: 下の表の「すること」。

| 状態 | すること |
|---|---|
| SteamVR が見つからない（`openvrpaths.vrpath` がない・読めない、`runtime` がない、`vrpathreg.exe` がない） | 何もしない。メインウィンドウに 1 行（意味:「SteamVR が見つかりません。SteamVR を入れてから、OpenUT を開き直してください」）。トラッキング、ペアリング、セットアップは、SteamVR がなくても使える |
| OpenUT のドライバーが、この場所で登録されていて、ほかの場所の登録がない | 何もしない |
| この場所が登録されていない | 登録する（2.2） |
| ほかの場所の OpenUT のドライバーが登録されている（置き場所を動かした、前の版のフォルダー） | ほかの場所の登録を外し、この場所を登録する（2.2） |
| VIVE Hub のドライバーが有効 | 聞く（2.3）。登録（上の 3 行）のあとで |

### 2.2 OpenUT のドライバーの登録

- **聞かずに登録する**（`RELEASE.md` の 3 章「アプリが受け持つ」）。SteamVR の道具（`vrpathreg.exe adddriver`）で SteamVR の登録のファイルを書き換えるだけで、機器には何も送らない（`walkthrough.md` の 1.8）。登録したら、メインウィンドウに 1 行（意味:「SteamVR に OpenUT を登録しました」。SteamVR が動いていれば「SteamVR を起動し直すと、トラッカーが出ます」を続ける。2.4）。
- **OpenUT の登録の見分け方**: `external_drivers` のフォルダーのうち、`driver.vrdrivermanifest` の `name` が `openut` のもの（`crates/openut-driver/package/openut/driver.vrdrivermanifest`）。フォルダーがもうない登録は、最後のフォルダーの名前が `openut` のものを、OpenUT の登録とみなす。場所のくらべは、大文字と小文字を区別せず、`/` と `\` をそろえ、末尾の区切りを除いてから行う。
- **ほかの場所の登録を外す**: OpenUT の登録のうち、この場所でないものを `vrpathreg.exe removedriver <その場所>` で外してから、この場所を `adddriver` する。同じ名前のドライバーが 2 つ登録されているときに SteamVR がどちらを読み込むかは分からないので（未確認）、古い登録を残さない。外すのは OpenUT の登録だけで、VIVE Hub やほかのドライバーの登録には触らない。
- 登録と外しのあと、`openvrpaths.vrpath` を読み直して、OpenUT の登録がこの場所の 1 つだけになっていることを確かめる。違えば失敗として扱う（2.5）。
- アプリのログに 1 行（登録した・していない、外した数、確かめた結果）。場所（フォルダーの名前）は書かない（利用者のフォルダー名を含みうるため。`k4-tracking.md` の 6.1 の 6 と同じ）。
- `openut driver register`・`unregister` は残す（開発用）。`register` も、ほかの場所の登録を外す形にそろえる（同じ関数を使う）。

### 2.3 VIVE Hub のドライバー

- **聞く条件**: VIVE Hub のドライバーが登録されていて（`external_drivers` に、最後のフォルダーの名前が `vive_ultimate_tracker` のものがある）、`steamvr.vrsettings` の `driver_vive_ultimate_tracker` の `enable` が `false` でなく、設定の `[steamvr] ask_hub_off` が `false` でないとき。起動のたびに確かめる（VIVE Hub の更新や起動で `enable` が戻るかは分かっていない。`k4-tracking.md` の 6.1 の 5）。
- **問い**（メインウィンドウの上のダイアログ。文言と見た目は UI/UX デザイン。9 章の 5）。意味:「VIVE Hub の SteamVR ドライバーが有効です。切ると、VIVE Hub を動かしたときに、SteamVR にトラッカーが二重に出ません。VIVE Hub に戻すときは、設定から戻せます」。選ぶもの:
  - `切る`: いまの `hub-off`（`k4-tracking.md` の 6.1 の 1〜6。書き換える前の写しと、戻すための記録も、いまのまま）。
  - `今は切らない`: 何もしない。次の起動で、また聞く。
  - `今後は聞かない`: 設定に `[steamvr] ask_hub_off = false` を書く。設定の画面（2.6）から、いつでも切れる。
- **SteamVR が動いているとき**: `hub-off` は書き換えない決まり（`k4-tracking.md` の 6.1 の 2）。問いは出す。`切る` を押したときに SteamVR が動いていれば、書き換えずに、ダイアログの中に 1 行（意味:「SteamVR を終了してから、もう一度押してください」）を出し、ダイアログを開いたままにする。
- 二重に出るのは、VIVE Hub のサーバーが動いているときだけの見込み（VIVE Hub のドライバーは、サーバーを起こさない。D-54）。ベータの利用者は VIVE Hub を動かさないので、切らなくても困らないことが多い。それでも聞くのは、VIVE Hub を自動で起動させたままの利用者がいるため（`RELEASE.md` の 3 章）。
- いまの `openut run` の起動の知らせ（`VIVE Hub の SteamVR ドライバーが有効です。…openut driver hub-off を実行してください。`。`src/run.rs`、`src/steamvr_settings/storage.rs`）は、統合版ではこの問いに置き換える。`run`（コンソールの形）では、いまのまま出す。

### 2.4 SteamVR が動いているとき

- OpenUT のドライバーの登録（2.2）は、SteamVR が動いていても行う。`openvrpaths.vrpath` は、SteamVR の設定（`steamvr.vrsettings`）と違い、SteamVR が終わるときに書き戻すものではない見込み（未確認。オーナーの確かめで見る。11 章の 2）。登録が効くのは、SteamVR を次に起動したとき。
- VIVE Hub のドライバー（2.3）は、SteamVR が動いていれば書き換えない（いまのまま）。

### 2.5 失敗したとき

- **登録できなかった**（`vrpathreg.exe` を起動できない、終わりの値が 0 でない、読み直して違う）: メインウィンドウに 1 行（意味:「SteamVR に OpenUT を登録できませんでした」）と、文書の該当のページを開くボタン（手で登録する方法。いまの `DriverError` が出している PowerShell の手順を、文書に移す。ドキュメント担当）。理由はアプリのログにだけ書く。起動は続ける（SteamVR に出ないだけで、ほかは使える）。次の起動で、またやり直す。
- **`hub-off` が失敗した**: いまの `hub-off` の文（場所を見つけられない、写しを書けない、など）を、ダイアログの中に 1 行で出す。次の起動で、また聞く。

### 2.6 設定の画面の操作

設定の画面に `SteamVR` の節を足す（見た目と置き場所は UI/UX デザイン。9 章の 5）。

| 行 | 値 | 操作 |
|---|---|---|
| OpenUT のドライバー | 登録済み、未登録、SteamVR が見つからない | `登録し直す`（2.2）、`登録を解除`（いまの `unregister`。OpenUT をやめるとき） |
| VIVE Hub のドライバー | 有効、切ってある、ない | 有効なら `切る`（2.3 の `切る` と同じ）。切ってあれば `VIVE Hub に戻す`（いまの `hub-on`） |

- `VIVE Hub に戻す` は `hub-on` だけを行い、OpenUT の登録は外さない。OpenUT のドライバーは、OpenUT から姿勢が届いた台だけを SteamVR に足すので（`walkthrough.md` の 1.3.4 の台の表）、OpenUT を動かさなければ何も出さない。SteamVR が動いていれば、書き換えずに 1 行（2.3 と同じ）。
- OpenUT をやめる手順は、文書に書く（`RELEASE.md` の 6 章の 7。ドキュメント担当）: 設定の `登録を解除` と `VIVE Hub に戻す` → OpenUT を終了 → フォルダーを消す → 要らなければ `%APPDATA%\OpenUT` と `%LOCALAPPDATA%\OpenUT` を消す。Windows の起動時の起動を入れていたら、先に切る。

## 3. バージョン（`RELEASE.md` の 2 章）

### 3.1 値

| 値 | 例 | 決め方 |
|---|---|---|
| 番号 | `0.1.0-beta.1` | `Cargo.toml` の `[workspace.package]` の `version`（`CARGO_PKG_VERSION`。番号の正はここ 1 か所） |
| コミット | `9bcdaf2` | 組み立てたコミットの先頭 7 文字（3.2）。分からなければ `不明` |
| 種類 | `リリース`、`開発版`、`試し用` | `試し用` は feature `unverified-commands` で組み立てたもの（いまの `（試し用）` と同じく、ビルドで決まる）。`リリース` は `release.yml` が組み立てたもの（3.2）。ほか（`build.yml`、CI、手元）は `開発版` |
| 表示の番号 | `0.1.0-beta.1`、`0.1.0-beta.1+dev` | リリースは番号のまま。開発版と試し用は、番号のあとに `+dev` を付ける |

- `+` からあとは、Semantic Versioning のビルドの付記で、番号のくらべでは無視される（semver.org の 10 章。12 章）。開発版は、同じ番号のリリースと「同じ」とくらべられ、次のリリースを「新しい」とくらべられる（4.3）。`RELEASE.md` の 2 章の `-dev` に代わるもの（理由は 3.4）。

### 3.2 組み立てのときに決める

- アプリ（`openut` のパッケージ）に組み立てのスクリプト（`build.rs`）を足す。環境変数を読んで、`cargo:rustc-env` でアプリに渡すだけにする（クレートは足さない。`git` も呼ばない。`git` のない環境でも組み立てられるように）。
  - コミット: `GITHUB_SHA`（GitHub Actions が、どのジョブにも入れる値。12 章）の先頭 7 文字。16 進の数字 40 文字でなければ `不明`。
  - リリース: `OPENUT_RELEASE_TAG`（`release.yml` だけが入れる。値はタグの名前）。値があるときは、`v` と `CARGO_PKG_VERSION` をつないだものと同じでなければ、組み立てを失敗させる（3.5 の検査の 2 重目）。同じなら `リリース`。値がなければ、試し用でなければ `開発版`。feature `unverified-commands` と `OPENUT_RELEASE_TAG` が両方あるときも、組み立てを失敗させる（試し用をリリースにしない）。
  - `cargo:rerun-if-env-changed` で、2 つの値が変わったら組み立て直す。
- 値は 1 か所（`openut::build_info`。入出力なしの構造体と、表示の文を作る関数）にまとめる。設定の画面、`--version`、アプリのログ、報告の束、更新の確かめは、すべてここから読む。いまの `openut::VERSION`（番号だけ）は残す。`src/lib.rs` のテスト（`0.0.0` と同じ）は、ワークスペースの `Cargo.toml` の番号と同じであることを確かめる形に直す（番号を上げるたびに直さなくてよいように）。

### 3.3 出す場所

| 場所 | 中身 |
|---|---|
| 設定の `バージョン情報` の `OpenUT` の行 | 表示の番号、コミット、種類。並べ方は UI/UX デザイン（9 章の 1）。いまの `（試し用）`（`settings-power.md` の 2.5）を引き継ぐ |
| `OpenUT.exe --version`（新しい引数） | 下の 4 行 |
| アプリのログ | 起動のたびの最初の行（試し用は、いまの印の行と許した命令の行のあと）: `OpenUT <表示の番号>　コミット <7 文字>　種類 <種類>`。統合版、`run`、ログ監視の形のどれでも書く |
| 報告の束 | `environment.txt` の先頭（5.1） |
| 更新の確かめ | 出さない（`User-Agent` に入れない。4.1） |

`--version` の出力（標準出力。誤りにしない）:

```
OpenUT 0.1.0-beta.1
コミット 9bcdaf2
種類 リリース
使える操作 トラッキング、ペアリング、セットアップ、電源の操作
```

- 4 行目は通常の範囲（1.3）。空なら `使える操作 なし（読むだけ）`。試し用のビルドでも通常の範囲を出す（`--try` で足せる範囲は出さない）。
- いまの「知らない最初の引数で `OpenUT {VERSION}` を出して 0 で終わる」動き（`src/cli.rs` の `dispatch` の `_ =>`）は、`--version` だけにし、ほかの知らない引数は、使い方を出して誤りで終わる（打ち間違いで、黙って版だけ出さないように）。

### 3.4 main のふだんのビルドの番号（`RELEASE.md` の 2 章との違い）

- `RELEASE.md` は、main のふだんのビルドを「次の番号に `-dev` を付けたもの（例: `0.1.0-beta.2-dev`）」としている。Semantic Versioning のくらべでは、`-` のあとの点で区切った識別子のうち、数字だけのものは、数字以外を含むものより前になる（semver.org の 11 章）。`2-dev` は数字以外を含むので、`0.1.0-beta.2` < `0.1.0-beta.2-dev` になり、`0.1.0-beta.10` も `0.1.0-beta.2-dev` より前になる。開発版から見ると、次のリリースが「古い」ことになり、更新の確かめ（4.3）が働かない。
- **この設計の形**: `Cargo.toml` の番号は、いちばん新しいリリースの番号（リリース用の PR で上げたら、その番号）のままにし、開発版は、表示で `+dev` を付ける（3.1）。リリースのあとに `-dev` へ上げる 2 本目の PR も要らない。
- PM に戻す（10 章の 1）。PM が `Cargo.toml` に開発版の番号を書く形を残すなら、くらべで正しく並ぶ形（例: リリースした番号に `.dev` を足した `0.1.0-beta.1.dev`。`beta.1` より後、`beta.2` より前）を選び直す必要がある。

### 3.5 タグと `Cargo.toml` の検査

- `release.yml` の最初の段（6.2）で、何も組み立てる前に確かめる: (1) タグの名前が、`v` と `openut` のパッケージの番号（`cargo metadata --no-deps --format-version 1` で読む）をつないだものと同じ。(2) 番号が Semantic Versioning の形で、ビルドの付記（`+`）を持たない。(3) タグのコミットが `main` の履歴にある（`git merge-base --is-ancestor`。レビューを経ていないブランチから配らないため）。(4) `CHANGELOG.md` に、その番号の節（`## <番号>` の見出し）がある（6.5）。(5) `release/verified.toml`（7 章）が読めて、`firmware` が空でない。どれかが違えば、何も組み立てずに失敗する。
- 2 重目: 組み立てのスクリプト（3.2）も、`OPENUT_RELEASE_TAG` と番号が違えば失敗する。
- CI（`verify.sh`）には足さない（タグのない PR では、確かめることがない）。

## 4. 更新の確かめ（`RELEASE.md` の 5 章）

### 4.1 問い合わせ

- `GET https://api.github.com/repos/Rytaryu/OpenUT/releases?per_page=20`（リリースの一覧。プレリリースも入る。下書きは、書き込みの権限のある人にしか返らないので、認証なしでは入らない）。`/releases/latest` は、プレリリースを返さないので使わない（ベータのあいだは、プレリリースしかない）。
- ヘッダー: `Accept: application/vnd.github+json`、`X-GitHub-Api-Version: 2022-11-28`（2028-03-10 まで使える）、`User-Agent: OpenUT`（GitHub は `User-Agent` のない問い合わせを断る。アプリの名前だけにし、版、PC、利用者の情報は入れない）。認証の値とクッキーは送らない。
- 送るのは、上のヘッダーと、HTTPS の接続に要るものだけ。GitHub には、利用者の IP アドレスが届く（文書に書く。ドキュメント担当）。
- `ETag`（`If-None-Match`）は使わない。認証なしの問い合わせでは、304 の応答も上限（IP ごとに 1 時間 60 回）に数えられる見込みで（公式の文書には、認証つきのときだけ数えないと書いてある）、得がない。起動のたびと 1 日 1 回なら、上限に届かない。

### 4.2 頻度

- 統合版とログ監視の形の、起動から 10 秒後に 1 回（起動の処理とぶつけない）。そのあとは、動いているあいだ 24 時間ごと。`run` とサブコマンドでは確かめない。
- 別のスレッドで行い、画面とトラッキングを待たせない。結果は、メインスレッドへ送る。
- 起動し直し（`mvp-integrated.md` の 2.9.4.4 の (6)）のたびにも確かめる（回数が増えても、上限に届かない）。

### 4.3 選び方

入出力のない関数 1 つ（入力: いまの表示の番号、応答の一覧。出力: 知らせる版か、なし）。

1. 応答の項目のうち、`draft` が `false` で、`tag_name` が `v` と Semantic Versioning の番号（ビルドの付記なし）をつないだ形のものだけを使う。ほかは捨てる（誤りにしない）。
2. いまの番号がプレリリース（`-` を持つ）なら、プレリリースと一般の版の両方を候補にする。一般の版なら、プレリリース（`prerelease` が `true`、または番号が `-` を持つ）を候補にしない（`RELEASE.md` の 5 章）。
3. 候補のうち、いちばん新しいものが、いまの番号より新しければ、それを知らせる。くらべは、ビルドの付記を除いた順（`semver` クレートの `Version::cmp_precedence`。`Version` の `Ord` は付記もくらべるので使わない。12 章）。
4. 例: `0.1.0-beta.1` → `0.1.0-beta.2` を知らせる。`0.1.0-beta.1+dev` → `0.1.0-beta.1` は知らせない（同じ）。`0.1.0-beta.2` → `0.1.0-beta.10` を知らせる。`0.1.0` → `0.2.0-beta.1` は知らせない。`0.1.0-beta.3` → `0.1.0` を知らせる。

### 4.4 応答の扱い

- 応答は、外から届いた値として扱う。読むのは 1 MiB まで（超えたら捨てる）。JSON として読めなければ捨てる。HTTP の状態が 200 でなければ捨てる。
- 使う欄は `tag_name`、`draft`、`prerelease`、`html_url`、`body` だけ。
- `html_url` は、`https://github.com/Rytaryu/OpenUT/releases/` で始まるときだけ、ボタンで開く。違えば、`https://github.com/Rytaryu/OpenUT/releases` を開く。
- `body`（変更の要点）は、Markdown を描かず、文字のままで、最初の 10 行・500 文字までを見せる。中のリンクは開かない。制御文字は除く。`body` がない（`null`）ときは、番号とボタンだけを出す。
- 時間の上限: つなぐまで 10 秒、全体で 30 秒。

### 4.5 つながらないとき

- 何も出さない（`RELEASE.md` の 5 章）。アプリのログに 1 行（`更新の確かめ　できませんでした　<理由の種類>`。種類は、つながらない、時間切れ、HTTP の状態の番号、読めない）。応答の中身と URL の問い合わせの部分は書かない。
- 前に知らせた版は、その起動のあいだは出したままにする。

### 4.6 切る設定

- `config.toml` の `[update] check`（既定 `true`）。設定の画面の `バージョン情報` に切り替えの行を置く（9 章の 1）。切ったら、その場で、それからの確かめを止める（動いている確かめは、結果を捨てる）。メインウィンドウの 1 行も消す。入れたら、すぐ 1 回確かめる。
- `false` のあいだは、どこにもつながない。

### 4.7 HTTP のクライアント

- **`ureq` 3.5.2**（MIT か Apache-2.0。2026-11-12。中に `unsafe` を持たないと README に書いてある）を、Windows の依存として足す。`default-features = false, features = ["rustls"]`（HTTPS は rustls と ring。信頼する証明書は、クレートに入っている Mozilla の一覧〔webpki-roots〕。`gzip` は要らない）。版は `=3.5.2` で固定する（main の次の版は、暗号の部品を aws-lc-rs に替える予定で、組み立てに要るものが変わりうるため。上げるときは、別の PR で確かめる）。
  - 選ばなかったもの: Windows の WinHTTP（`windows` の `Win32_Networking_WinHttp`。呼ぶのに `unsafe` が要る）。`minreq` 3.0.0（ISC。使える。`ureq` のほうが使われていて、時間の上限と大きさの上限の設定がそろっている）。`attohttpc`（MPL-2.0）。Windows の `curl.exe` を起動する形（クレートは要らないが、ない PC がありうる）。
  - 足したクレートのライセンスの文は、`package-licenses.mjs` が配布物に入れる（見つからなければ組み立てが失敗する。`settings-power.md` の 2.6）。`ring` のライセンスの文の置き場所が、いまのスクリプトで見つかるかは、実装で確かめる。
- **`semver` 1.0.28**（MIT か Apache-2.0）を足す（4.3 のくらべ。Windows でなくてもテストするので、ふつうの依存）。

### 4.8 その先: アプリの中での入れ替え（いまは作らない。見込みだけ）

- **置き場所**: zip を `%LOCALAPPDATA%\OpenUT\updates\<番号>\` に落とし、展開したものを、新しい版のフォルダーとして置く。いまの版のフォルダーは上書きしない（SteamVR が動いているあいだは、ドライバーの DLL を替えられない。`RELEASE.md` の 5 章）。新しい版を起動すれば、2.2 の「ほかの場所の登録を外す」でドライバーの登録が移り、1.5 の書き直しで Windows の起動時の起動の登録も移る。
- **確かめ方**: SHA-256 は、同じリリースに載っているので、壊れていないことしか分からない（リリースそのものを替えられたら、一緒に替わる）。候補は次の 3 つ。署名を決めるとき（一般に公開する前。`RELEASE.md` の 8 章の 4）に、PM とオーナーが選ぶ。
  1. コード署名（Authenticode）を、Windows に確かめさせる（署名に費用がかかる。12 章）。
  2. 来歴の証明（Sigstore の束）を、アプリが確かめる（大きなクレートが要る）。
  3. OpenUT だけの鍵（ed25519 など）で zip に署名し、公開鍵をアプリに入れる（鍵は GitHub の Secrets に置く。小さく作れる）。
- **起動し直し**: いまの仕組み（`src/restart.rs`）は、同じ実行ファイルしか起動しないので、別の版を起動する形を足す。

## 5. 報告の束（`RELEASE.md` の 7 章、PRD の L-1・L-4）

### 5.1 入れるもの・入れないもの

| 入れるもの | 中身 | 処理 |
|---|---|---|
| `README.txt` | 束の中身の一覧、作った日時（UTC）、入れなかったものとその理由、**ドングルの記録にはトラッカーの位置と向き（体の動き）が入ること**（L-4） | — |
| `environment.txt` | `--version` の 4 行（3.3）、Windows の版（`sysinfo` の名前と版）、SteamVR が見つかるか、OpenUT のドライバーの登録の状態と VIVE Hub のドライバーの状態（いまの `openut driver status` と同じ中身。場所は出さない）、VIVE Hub のサーバーが動いているか、ドングルがあるか、いまつながっているトラッカーの台数とそれぞれのファームウェアの版、`config.toml` のうち既定と違う項目（名前と、形の決まった値だけ。自由に書ける文字の値は入れない。5.2 の 1） | 5.2 の 1〜3 と確かめ |
| `logs\openut-YYYYMMDD.log` | アプリのログ。新しい日から 7 日分まで、合わせて 10 MB まで（5.3） | 5.2 の 2・3 と確かめ |
| `dongle\<名前>.jsonl` | ドングルの記録。いちばん新しいもの 1 つで、24 時間以内に終わったものだけ（5.5） | `openut-dongle` の匿名化（`export --anonymize` と同じ関数。残っていないかの確かめつき。`m2-dongle-reader.md` の 8.4.2）。そのあと 5.3 の上限 |

| 入れないもの | 理由 |
|---|---|
| `tracker-names.json`、`restart-handoff.json` | シリアル番号を持つ |
| `hub-driver.json`、`steamvr-settings-backup\` | 利用者の SteamVR の設定 |
| `calibration.json`、`calibration-attempts\` | SteamVR のプレイエリアの識別番号（L-1 で置き換える値）を持ちうる（未確認）。要るときは、PM が個別に頼む |
| `summary\` | ログ監視の集計。ベータでは使わない |
| VIVE Hub のログ、SteamVR のログ | 利用者のフォルダー名や、ほかの機器のシリアル番号を持ちうる。要るときは、PM が個別に頼む |
| トラッカーの中のログ | ベータでは求めない（`RELEASE.md` の 7 章） |

### 5.2 置き換えと確かめ（L-1）

束に、PRD の L-1 と 11 章の値（PC の名前、利用者の名前とフォルダー名、シリアル番号、無線のアドレス、トラッカー同士の Wi-Fi の名前とパスワード、SteamVR のプレイエリアの識別番号）を入れない。**値の長さによらず守れるように、次の 1〜3 を重ねる**（#588 のレビュー。初版は「3 文字に満たない値は、置き換えも確かめもしない」とだけ書いていて、2 文字の PC の名前を含む共有フォルダーの場所を `log_dir` にすると、その名前が `environment.txt` に入った）。

1. **自由な文字を写さない（`environment.txt`）**: `environment.txt` は、OpenUT が決めた項目だけを、OpenUT が作った文で書く。利用者の環境から来る自由な文字は写さない。
   - `config.toml` の既定と違う項目は、OpenUT が知っている項目なら、名前を書く。値を書くのは、**形の決まった値**だけ: 真偽、数、その項目で設定の読み取り（`src/config.rs`）が受け付ける決まった語（`bridge.angular_velocity` の `off`・`body`、`space.axis_map`・`space.body_rotation` の軸の組、`tracker.handedness`・`tracker.camera_axis`・`tracker.progress` の語）、`k4.wifi_country`（無線の国の設定。読み取りが受け付ける英大文字 2 文字だけ。ネットワークの名前やパスワードではなく、L-1 の値でもない）。設定の読み取りが受け付けない値は、値を書かずに `（読めない値）` と書く。
   - **利用者が自由な文字を書ける項目は、値を書かない**: 場所（`log_dir`）、プロセスの名前（`watch.hub_process_names`）などは、名前と `（既定と違う。値は入れない）` だけを書く。2 文字の PC の名前を含む共有フォルダーの場所（例: `\\AB\share\logs`）を `log_dir` にしても、場所は束に入らない。
   - 項目ごとに、値を書くか書かないかを、表（REL-5 の `src/report.rs`）で決める。表にない項目は、値を書かない側に入れる（あとで項目を足したときに、自由な文字の値が知らずに入らないため）。
   - OpenUT が知らない項目（`config.toml` に利用者が書いた、表にない名前）は、名前も書かず、数だけを書く（名前も自由な文字のため）。
   - ほかの行（Windows の版、ドライバーの状態、トラッカーの台数とファームウェアの版など）は、状態の語、版の番号、数だけで書く。場所は書かない（いまの `openut driver status` と同じ）。
2. **場所の中の名前を、長さによらず置き換える（アプリのログと `environment.txt`）**: 場所の形から、意味の分かる部分を見つけて、別名にする（大文字と小文字を区別しない）。
   - `\Users\<名前>`・`/Users/<名前>` の `<名前>`（次の `\`・`/`・空白・引用符・行の終わりまで）→ 利用者の別名（`USER-1` など）。VIVE Hub のログの匿名化（`crates/openut-anonymize/src/scan.rs` の `\users\` の扱い）と同じ見つけ方で、終わりの区切りを広げたもの。
   - UNC の場所 `\\<PC の名前>\`・`//<PC の名前>/` の `<PC の名前>`（次の `\`・`/` まで）→ PC の別名（`PC-1` など）。`\\?\`・`\\.\`（Windows の長い場所と機器の書き方）の `?`・`.` は名前ではないので置き換えず、`\\?\UNC\<PC の名前>\` の `<PC の名前>` を置き換える。URL の `//`（`https://` のように、すぐ前が `:`）は、場所ではないので除く。
   - 利用者のフォルダーの場所（`USERPROFILE`。`\` と `/` の両方の書き方）の全体。
3. **知っている値を、文の中から置き換える（アプリのログと `environment.txt`）**: OpenUT が知っている値のうち、3 文字以上のものを、文のどこにあっても置き換える（大文字と小文字を区別しない）。PC の名前（`COMPUTERNAME`）、利用者の名前（`USERNAME`）、トラッカーの名前の表にあるシリアル番号、その起動で知ったトラッカーとドングルのシリアル番号と無線のアドレス、知っていればトラッカー同士の Wi-Fi の名前とパスワード。別名の形は `openut-anonymize` にそろえる（`TRACKER-1` など。対応の表は束に入れない）。**1〜2 文字の値は、ふつうの文の中では置き換えない**（`ok`、`id`、`ms` のような語に当たり、ログが読めなくなるため）。1〜2 文字の値は、1 と 2 と、下の「短い値が文に出ない理由」で守る。

- **確かめ**: 置き換えたあと、ファイルごとに次を確かめ、1 つでも外れたら、そのファイルを入れない。
  - 3 の値（3 文字以上）が、1 つも残っていない（大文字と小文字を区別しない）。
  - 2 の場所の形（`\Users\`・`/Users/` のあとの部分、UNC の最初の部分）が、すべて別名になっている（1〜2 文字の名前も、ここで見つかる）。
- **短い値が文に出ない理由**（1〜2 文字の値は、ふつうの文の中では確かめられないので、入りうる所をなくしておく）:
  - `environment.txt` は、1 のとおり、自由な文字を写さない。
  - アプリのログは、場所とシリアル番号を書かない（いまの決まり。`k4-tracking.md` の 6.1 の 6、`mvp-integrated.md` の 2.4.5 など）。**PC の名前と利用者の名前も書かない**（この章で決める。いまのコードで `COMPUTERNAME` を読むのは、VIVE Hub のログの匿名化〔`src/cli.rs` の `local_pc_name`〕だけで、アプリのログには書いていない）。束を作るときに読む PC の名前と利用者の名前は、置き換えと確かめだけに使い、ログに書かない。
  - Wi-Fi の名前とパスワードは、それを持つ型（`openut_dongle::decode::WifiSecret`。試し用のビルドでは `openut_command::WifiSecret` も）が、表示で `[redacted]`・`WifiSecret(<redacted>)` しか出さないので、ログの文に入らない。
  - ドングルの記録は、許した欄だけから作り直し、個人の情報を含む文字列の知らせは、値の長さによらず、種類の文字と同じ長さの置き換えにする（`m2-dongle-reader.md` の 8.4.2）。
- 知らない値（OpenUT が一度も見ていないシリアル番号など）は、見つけられない。だから、アプリのログに、シリアル番号と場所をもともと書かない決まりを守る。L-1 の「残っていないことを確かめる手段」は、ここでは、知っている値（3）と場所の形（2）について行う。
- **ドングルの記録**: `openut-dongle` の匿名化と確かめ（いまの `openut-dongle export --anonymize` と同じ関数を、`openut.exe` から呼ぶ。配布物には `openut-dongle.exe` を入れない。`RELEASE.md` の 3 章）。確かめで止まったら、入れない。
- **入れられなかったとき**: そのファイルを入れずに、ほかのものだけで束を作る（ログだけでも役に立つため）。`README.txt` と、結果の 1 行（意味:「〇〇は、個人の情報を除けなかったため、入れていません」）で知らせる。入れられるものが 1 つもなければ、束を作らず、失敗の 1 行を出す。

### 5.3 大きさ

- **zip で 25 MB 以下**にする（GitHub の Issue に添付できる大きさが、zip では 25 MB まで。12 章）。
- 入れる前の上限（仮の値）: アプリのログは、合わせて 10 MB まで（新しい日から入れ、超える日は入れない。いちばん新しい日だけで 10 MB を超えるときは、その日の終わりの 10 MB 以内の、完全な行だけ）。ドングルの記録は、匿名化したあとで 100 MB まで（超えるときは、先頭の 1 行〔ヘッダー〕と、終わりの部分の完全な行だけを入れる）。
- **行の途中で切らない**（#588 のレビュー）: 終わりの部分は、上限の位置が行の途中なら、次の行の頭から入れる（アプリのログも、ドングルの記録の JSONL も同じ。行は `\n` で分ける。UTF-8 の文字の途中でも切れない）。ドングルの記録は、ヘッダーの行をそのまま残し（書き換えない。`anonymized: true` もそのまま）、そのあとに、終わりの部分の記録の行を、元の順で並べる。途中を除いたことと、除いた行の数は、`README.txt` に書く（記録の中には書かない。いまの読み手が知らない行を足さないため）。
- 上限を当てた記録は、いまの読み手（`openut-dongle` の `record::reader`。`decode`・`summary` が使う）で読み直せる。読み手は、ヘッダーのあとの記録の行を順に読み、時刻が戻った行だけを数える（`crates/openut-dongle/src/record/reader.rs`）ので、途中の行がなくても読める。これをテストで確かめる（REL-5 の (d)）。
- 上限は、記録が圧縮で 5 分の 1 ほどになることから決めた（`tests/fixtures/dongle/k6-setup-2026-12-05/host-lost.record.jsonl` の 932,626 バイトが、gzip で 188,034 バイト。設計担当が 1 つの記録で測った。zip の deflate もほぼ同じ見込み）。できた zip が 25 MB を超えたら、記録を入れない形で作り直し、`README.txt` と結果の 1 行に書く。
- 値は 1 か所に置く（実装は、手元の記録で測って直してよい。直したら PR に書く）。

### 5.4 作る時、置く場所、開き方

- 作るのは、設定の `問題を報告する` を押したときだけ。別のスレッドで作り、画面を待たせない（作っているあいだの見え方は UI/UX デザイン）。**自動では送らない。**
- 置く場所: `%LOCALAPPDATA%\OpenUT\reports\OpenUT-report-<YYYYMMDD-HHMMSS（UTC）>.zip`。新しいものから 5 つだけ残す。作りかけのファイルは、同じフォルダーの別の名前で書き、できてから名前を替える（失敗したら消す）。
- できたら、エクスプローラーで、そのファイルを選んだ形で開く（`explorer.exe /select,<場所>`。`settings-power.md` の 2.6 の `ライセンス` と同じく、`std::process::Command` で起動し、起動できたかだけを見る）。
- 束の名前と中身に、シリアル番号と場所を入れない（5.2）。
- zip を作るクレート: **`zip` 9.9.0**（MIT。2026-11-28）を `default-features = false, features = ["deflate-flate2"]` で、**`flate2` 1.1.11**（MIT か Apache-2.0）を `default-features = false, features = ["rust_backend"]`（miniz_oxide。安全な Rust だけ）で足す。Windows でなくてもテストするので、ふつうの依存。`zip` の最低の Rust の版（1.89）は、いまの版（`rust-toolchain.toml` の 1.100.0）を満たす。

### 5.5 次の起動で記録を残す

- ドングルの記録は、ふだん取らない（1.7）。報告にドングルの記録が要るときのために、設定の `問題の報告` の節に `次の起動で記録を残す` を置く（既定は切。見た目は UI/UX デザイン）。入れると、`config.toml` の `[record] next_start = true` を書く。
- 統合版は、起動のときにこの値が `true` なら、`--record` と同じに記録を取り（いまの 60 分の上限のまま。`src/run/recording.rs`）、すぐに `false` に書き戻す。**記録を取るのは、その 1 回の起動だけ**（ディスクを使い続けないため）。起動し直し（2.9.4.4）でも、もう一度は取らない。書き戻せなかったときは、記録を取らない（取り続けないため）。
- 使い方（文書に書く。ドキュメント担当）: PM が報告を読んで、ドングルの記録が要るときに、利用者に頼む。「`次の起動で記録を残す` を入れて、OpenUT を開き直し、同じことをしてから、`問題を報告する` を押す」。

## 6. リリースの仕組み（`release.yml`。`RELEASE.md` の 4 章）

### 6.1 流れ

PM のリリース用の PR（`Cargo.toml` の番号、`CHANGELOG.md`、`release/verified.toml`〔7 章〕）→ レビューと CI → main に入る → PM が、そのコミットにタグ `v<番号>` を付けて押す → `release.yml` が動く → 下書きのリリース → オーナーが候補を確かめて、公開のボタンを押す（配布の了承。#396）。

### 6.2 検査（何も組み立てる前）

3.5 の (1)〜(5)。

### 6.3 組み立てと zip の中身

- `windows-latest` で、`cargo build --release --locked --target x86_64-pc-windows-msvc -p openut --bin openut`（feature なし）と `-p openut-driver`。環境変数 `OPENUT_RELEASE_TAG` にタグの名前（`github.ref_name`）を入れる。
- zip の名前は `OpenUT-<番号>-windows-x64.zip`。中は、フォルダー `OpenUT-<番号>\` 1 つ:
  - `OpenUT.exe`（組み立てた `openut.exe` の名前を替えたもの）
  - `openut\`（SteamVR のドライバーのフォルダー。いまの `build.yml` と同じ作り）
  - `licenses\`（いまの `package-licenses.mjs`）
  - `README.txt`（はじめにすること 5 行と、文書の場所。`.github/release-package/README.txt` に PM が書き、`{version}` を番号に置き換える）
  - `VERSION.txt`（`--version` の出力。6.4）
- 開発用の道具（`openut-dongle.exe` など）は入れない（`RELEASE.md` の 3 章）。
- **版ごとのフォルダーにする理由**: 展開すると、前の版と別のフォルダーになるので、SteamVR が前の版のドライバーの DLL を使っていても置ける。前の版のフォルダーを残せば、戻すのも簡単（`RELEASE.md` の 4 章「前の版は消さない」）。新しい版を開けば、ドライバーの登録（2.2）と Windows の起動時の起動の登録（1.5）が移る。設定とデータは、フォルダーの外（8 章）。
- 実行ファイルの名前は `OpenUT.exe`。Windows のファイルの名前は大文字と小文字を区別しないので、`openut.exe` という名前を前提にしたコードがあっても、ふつうは同じに動く。実装で、自分の実行ファイルの名前をくらべる所（プロセスの一覧など）が、大文字と小文字を区別しないことを確かめる。`build.yml` の開発版の名前（`openut.exe`）は変えない（#376 の手順が使っている）。

### 6.4 試し用の印の検査と、動くかの確かめ

- `trial-package.sh` の「既定の配布物のどのファイルにも、試し用の印がない」検査を、別のスクリプト（`.github/scripts/check-no-trial-marker.sh <フォルダー>`）に分け、`build.yml`（いまの順のまま）と `release.yml` の両方から呼ぶ。検査が効いていること（試し用の実行ファイルには印がある）は、いまのまま、`build.yml` が main のプッシュのたびに確かめる。`release.yml` では試し用を組み立てない。
- `OpenUT.exe --version` を動かし（1.4 のとおり、パイプで読む）、1 行目が `OpenUT <番号>`、3 行目が `種類 リリース` であることを確かめる。違えば失敗。出力を `VERSION.txt` にする。

### 6.5 SHA-256、来歴の証明、下書きのリリース

- `sha256sum` で zip の SHA-256 を出し、`OpenUT-<番号>-windows-x64.zip.sha256` として添え、説明にも書く。
- **来歴の証明**: `actions/attest@v4`（`subject-path` は zip）。`actions/attest-build-provenance` は、v4 から `actions/attest` のラッパーになり、新しく使うなら `actions/attest` を、と公式の README にある。公開のレポジトリなら、無料のプランで使える。確かめ方は `gh attestation verify OpenUT-<番号>-windows-x64.zip --repo Rytaryu/OpenUT`（証明は zip のハッシュに結び付くので、zip のまま確かめる。文書に書く）。
- **下書き**: `gh release create v<番号> --draft --verify-tag --title "OpenUT <番号>" --notes-file notes.md <zip> <sha256>`。番号が `-` を持てば `--prerelease` を足す。`--verify-tag` で、タグがなければ作らずに止める。同じタグのリリース（下書きも）がすでにあれば、作らずに失敗する（作り直すときは、PM が下書きを消してから、ワークフローを動かし直す）。
- **説明**（`notes.md`）: 1 行目にクローズドベータの注意（`RELEASE.md` の 4 章。文は `.github/release-package/notes-header.md` に PM が書く）、`CHANGELOG.md` のその版の節（`## <番号>` の見出しから、次の `## ` の前まで）、確かめた組み合わせ（7 章）、`--version` の出力（通常の範囲を含む。1.3）、SHA-256、確かめ方（`gh attestation verify`）。
- **公開しない**: ワークフローは公開のボタンを押さない。オーナーが押す（`RELEASE.md` の 4 章）。`GITHUB_TOKEN` で作ったリリースの出来事は、ほかのワークフローを起こさない（12 章）。
- **変えられないリリース**（GitHub の immutable releases。2025-10-28 から一般に使える）: レポジトリの設定（Settings → Releases → `Enable release immutability`）で入れると、公開したあとのリリースのファイルとタグが替えられなくなり、GitHub がリリースの証明を付ける。下書きを作ってからファイルを付けて公開する、この流れと合う。入れると、消したリリースのタグの名前も使い直せない（作り直すときは、次の番号にする）。入れるかは、オーナーが決める（10 章の 9）。

### 6.6 権限と起動の条件

- ワークフローの既定は `permissions: {}`。ジョブに `contents: write`（リリースを作る）、`id-token: write`・`attestations: write`（来歴の証明）だけを付ける。`GITHUB_TOKEN` のほかの Secrets は使わない。
- 動くのは `push: tags: ['v*']` だけ。`workflow_dispatch` は置かない（作り直しは、ワークフローの実行のやり直し）。同じタグで同時に動かない（`concurrency`）。
- ワークフローは `.github/` の下なので、作るのは実装の項目（REL-7。#584）、直すときは PM（`roles/README.md` の 6 章）。

### 6.7 `build.yml` との関係

- `build.yml` は、いまのまま（main のプッシュで、開発版と試し用の成果物）。変えるのは、印の検査をスクリプトに分けることだけ（6.4）。開発版は、3.1 の種類 `開発版` で、表示の番号に `+dev` が付く。

## 7. 確かめた組み合わせの知らせ（`RELEASE.md` の 2 章）

- **一覧**: 新しいファイル `release/verified.toml`（PM が持つ。リリース用の PR で直す。オーナーが候補のビルドで確かめた組み合わせ）。

  ```toml
  # トラッカーのファームウェアの版（名乗りの NAV1 の値）
  firmware = ["1.0.999.178"]

  [tested]
  vive_hub = "<VIVE Hub のランタイムの版>"
  steamvr = "<SteamVR の版>"
  headset = "<ヘッドセットの名前>"
  ```

  値は例（`1.0.999.178` は `commands.md` の 7 章の解析のときのファームウェア）。実際の値は、PM がオーナーの記録（`NAV1`）から書く。シリアル番号は書かない。
- **アプリが使うのは `firmware` だけ**。組み立てのときに `include_str!` で取り込み、入出力なしの関数で読む（読めない形なら、テストが落ちる）。`[tested]` は、`release.yml` が説明に写す（6.5）。
- **知らせ**: トラッカーの `NAV1` が届いたとき（`openut-runtime` の `Input::Firmware`）、その値が一覧にない（前後の空白を除いて、文字が同じものがない）なら、メインウィンドウに 1 行（意味:「このトラッカーのファームウェア（{版}）は、この版の OpenUT で確かめていません」。文言は UI/UX デザイン。9 章の 6）と、アプリのログに 1 行。**止めない**（トラッキングも操作もそのまま）。同じ値は、その起動で 1 回だけ。
- 一覧が空なら、知らせない（main の開発版で、一覧を書く前に出さないため。リリースは 3.5 の (5) で空にならない）。
- 判定は入出力のない関数（入力: 一覧、届いた値。出力: 知らせるか）。開発版と試し用でも同じに知らせる。
- ファームウェアの更新は VIVE Hub で行う（D-11）。知らせの文に、更新の仕方は入れない（文書に書く）。

## 8. 設定とデータの持ち越し（`RELEASE.md` の 5 章）

- **足す設定**（`config.toml`）: `[update] check`（4.6。既定 `true`）、`[steamvr] ask_hub_off`（2.3。既定 `true`）、`[record] next_start`（5.5。既定 `false`）。ないときは既定。型が違うとき（例: `check = "yes"`）は、その項目だけ既定にする（いまの `[bridge]` の項目ごとの扱いと同じ。`src/config.rs`）。
- **書くとき**: いまの `save_selections` と同じく、ほかの表と値を残して書き直す。新しい版が足した項目を、古い版が設定の画面で書き直したときに消さない。古い版で開いても、知らない項目は読み飛ばされる（`deny_unknown_fields` を使っていない。足す 3 つは、知らない項目で全体を既定にする表〔`rules`・`state`・`notice`・`summary`〕の中に置かない）。
- **版の印**（`schema` の番号）は、いまは足さない。形を変える（名前や意味を変える）ときに、その PR で足し、古い形を読めるようにする。読めないときは、退避して新しく作り、1 行で知らせる（トラッカーの名前の表〔`src/paths.rs` の `TrackerNamesFile::load`〕と同じ扱い）。
- **`config.toml` が読めない**（TOML の誤り）ときは、いまのまま、既定で動いて 1 行で知らせ、ファイルは書き換えない（利用者の設定を消さない）。足す 3 つの値を書けないので、`今後は聞かない` と `次の起動で記録を残す` は保存できない（いまの「設定を保存できませんでした」の 1 行。`settings-power.md` の 2.2）。`次の起動で記録を残す` は、保存できなければ記録を取らない（5.5）。
- **データ**（`%LOCALAPPDATA%\OpenUT`）: 足すのは `reports\`（5.4）だけ。ほかは変えない。
- **前の版に戻したとき**: 新しい項目は、古い版では読み飛ばされる。`reports\` は、古い版では使わない。ドライバーの登録は、古い版のフォルダーを開けば、2.2 で古い版に戻る（2.2 を持たない版〔この設計の前の版〕に戻したときは、`openut driver register` で手で戻す）。

## 9. UI/UX デザインへの問い（#583 に足すもの）

設計は、何をいつ見せるか（状態、意味、流れ）までを決めた。見た目、文言、置き場所は UI/UX デザイン担当が決める（`roles/design.md`）。

1. **`バージョン情報`**: 表示の番号・コミット・種類の並べ方（3.1、3.3）。`更新を確かめる` の切り替えの行（4.6）。新しい版があるときの表示（番号、変更の要点〔4.4 の 10 行・500 文字の文字のまま〕、ダウンロードのページを開くボタン）。確かめた組み合わせ（7 章）を出すか。
2. **メインウィンドウの、新しい版の 1 行**（4.3。VR の中と通知には出さない）。押せる形にするか（設定の `バージョン情報` を開く、など）。
3. **`ヘルプ`**: いまの `使い方`（レポジトリのページを開く）を、文書のページに向ける。開くのは、リリースでは `https://github.com/Rytaryu/OpenUT/blob/v<番号>/docs/guide/`、開発版と試し用では `blob/main/docs/guide/`（その版の文書と食い違わないように。`RELEASE.md` の 6 章）。行の名前を `ヘルプ` に替えるか、残すか。画面ごとの入口を置くか（置くなら、どの画面のどこに。2.5 の手で登録する方法のボタンを含む）。
4. **`問題を報告する`**: 節 `問題の報告` を出す（いまは出さない決まり。`settings-power.md` の 2.7、`screens.md` の 2.6 を変える）。ボタン、作っているあいだ、できたとき（フォルダーが開く。自動では送らないこと、個人の情報を除いたこと、中身を確かめてほしいこと、ドングルの記録には体の動きが入ること〔L-4〕が伝わる文）、一部を入れなかったとき（5.2）、失敗したとき。`次の起動で記録を残す` の行（5.5。「次の 1 回の起動だけ」が伝わる文）。報告先（GitHub の Issue の作成のページを開くボタンを置くか）は、`RELEASE.md` の 8 章の 2 が決まってから。
5. **SteamVR**: 登録した・登録できなかった・SteamVR が見つからないの 1 行（2.1、2.2、2.5）。VIVE Hub のドライバーの問い（2.3。3 つの選び方と、SteamVR が動いているときの 1 行）。設定の `SteamVR` の節（2.6）。
6. **確かめていないファームウェアの 1 行**（7 章）。
7. **通常のビルドで、範囲にない操作の入口を出さない形**（1.3）。移す PR が入るまでの開発版だけの形なので、見直しが要らなければ、それでよい。

## 10. `RELEASE.md` と食い違う所、変えたほうがよい所（PM に戻す）

1. **main のふだんのビルドの番号**（`RELEASE.md` の 2 章）: `-dev` は、Semantic Versioning のくらべで、同じ番号のリリースより後になる。`Cargo.toml` はリリースの番号のままにし、開発版は表示で `+dev` を付ける形にした（3.4）。リリースのあとの番号を上げる PR も要らなくなる。
2. **リリース用の PR で変えるもの**（2 章「`version` と `CHANGELOG.md` だけ」）: 確かめた組み合わせの一覧 `release/verified.toml`（7 章）も変える。
3. **報告の束のドングルの記録**（7 章「その日のドングルの記録」）: 記録はふだん取らない（3 章）ので、束に入るのは、`次の起動で記録を残す` で取った記録（24 時間以内のいちばん新しいもの）だけ（5.5）。報告を読んだ PM が、要るときに頼む形。
4. **zip の中**（3 章）: 中に `OpenUT-<番号>\` のフォルダーを 1 つ置く形にした（6.3。展開し直すたびに、前の版と別のフォルダーになる）。文書の「更新の仕方」は、新しい版のフォルダーを開く形になる。
5. **Mark of the Web**（3 章の SmartScreen）: エクスプローラーで zip を展開したとき、中の `OpenUT.exe` に「インターネットから来た」印が付き、SmartScreen の警告が出るかは、公式の文書で確かめられなかった（未確認）。もう 1 台の PC の確かめ（`RELEASE.md` の 1 章の 4）で見る（11 章の 2）。Windows 11 の Smart App Control が入っている PC では、署名のないファイルの起動が止められる（Microsoft の文書。12 章）。文書の「はじめに」に書くか、PM が決める。
6. **Windows の起動時の起動**（3 章の「`--autostart` との関係」）: 統合版がトレイで始まるので、確かめた命令のうち起動のときに送るもの（起こす並びなど）が、サインインのときにも出る（1.5。既定は切のまま）。利用者から見える動きが変わるので、知らせる。
7. **ログ監視だけの形**（3 章「設定か引数で選ぶ」）: 引数 `--log-watch` だけにした（1.6）。設定の行は作らない。
8. **コード署名の費用**（8 章の 4）: Microsoft の Artifact Signing（前の名前は Trusted Signing）は月 9.99 ドル（Basic）から。個人で使えるのは、米国とカナダにいる開発者だけ（組織は日本を含む国で使える）。OV 証明書は年 150〜300 ドル。オープンソースのプロジェクトには、SignPath Foundation の無料の署名がある。EV 証明書でも、SmartScreen の警告はすぐには消えなくなった（どれも 12 章の Microsoft の文書）。署名を決めるときの材料。
9. **変えられないリリース**（4 章）: 入れるかをオーナーに聞くのがよい（6.5）。入れると、配った zip が替えられていないことを、`gh release verify-asset` で確かめられる。

## 11. 確かめ方

### 11.1 自動のテスト（実装の項目ごと。`implementation-plan.md` の 25 章）

- 起動の引数の読み取り（1.2 の表の行ごと。通常のビルドと試し用のビルド）。通常の範囲の表と `commands.md` の照合（1.3）。
- ドライバーの「すること」の関数（2.1 の表の行ごと。場所のくらべの大文字と小文字、`/` と `\`、末尾の区切り。マニフェストの名前が読めない登録。VIVE Hub の登録の有無と `enable` と `ask_hub_off` の組）。
- 表示の番号と種類（3.1。リリース、開発版、試し用。`OPENUT_RELEASE_TAG` の食い違い）。`--version` の 4 行。
- 更新の選び方（4.3 の例をすべて。下書き、形の違うタグ、ビルドの付記つきのタグ、プレリリースと一般の版の組、空の一覧）。応答の扱い（4.4。大きすぎる、JSON でない、URL が違う、`body` が `null`・長い・制御文字）。通信は切り離して、応答の文字列を入れて確かめる。
- 報告の束（5 章。`environment.txt` に自由な文字の値を書かない、場所の中の名前を長さによらず置き換える、1〜2 文字の架空の PC の名前・利用者の名前・Wi-Fi の名前とパスワードを含む入力から、その値を出さない、置き換えと確かめ、残っていたら入れない、上限、ヘッダーと終わりの完全な行、上限を当てた記録を読み直せる、zip の中の名前、5 つだけ残す）。`次の起動で記録を残す` の書き戻し（書けないときは取らない）。
- 確かめた組み合わせ（7 章。一覧が空、ある、ない、空白）。
- 設定（8 章。3 つの項目の既定、型の違い、知らない項目を残して書き直す）。

### 11.2 オーナー（#376 に足す。候補のビルドで。手順は実装の PR が書く。#584）

1. もう 1 台の PC（開発に使っていない PC）で、リリースの下書きの zip を落として展開し、`OpenUT.exe` を開く。SmartScreen の出方（10 章の 5）、コンソールが出ないこと、SteamVR の登録の 1 行、VIVE Hub のドライバーの問い（VIVE Hub が入っていれば）。
2. SteamVR を起動して、トラッカーが出ること。
3. SteamVR を動かしたまま、新しいフォルダーに置いた版を開く。SteamVR を起動し直すと、OpenUT のトラッカーが 1 組だけ出ること（2.2、2.4 の未確認）。
4. `問題を報告する` で束を作り、中身（5.1）を見る。シリアル番号と PC の名前が入っていないこと。
5. 更新の知らせ（もう 1 つ新しいプレリリースを公開したあと。`RELEASE.md` の 4 章の流れで、2 回目のリリースのときに見る）。
6. `OpenUT.exe --version > v.txt` で、4 行が書けること（1.4 の未確認）。

## 12. 出どころ（外の仕組み。2026-12-05 に読んだ）

| 事柄 | 出どころ |
|---|---|
| リリースの一覧と `/releases/latest`（プレリリースを返さない）、下書きは書き込みの権限のある人にだけ返る、欄（`tag_name`、`draft`、`prerelease`、`html_url`、`body`） | https://docs.github.com/en/rest/releases/releases |
| `X-GitHub-Api-Version`（`2022-11-28` は 2028-03-10 まで） | https://docs.github.com/en/rest/about-the-rest-api/api-versions |
| `User-Agent` がない問い合わせは断られる | https://docs.github.com/en/rest/using-the-rest-api/getting-started-with-the-rest-api |
| 認証なしは IP ごとに 1 時間 60 回 | https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api |
| 304 が上限に数えられないのは、認証つきのとき | https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api |
| 来歴の証明（`actions/attest@v4`、権限、公開のレポジトリなら無料のプランで使える） | https://docs.github.com/en/actions/how-tos/secure-your-work/use-artifact-attestations/use-artifact-attestations 、https://github.com/actions/attest 、https://github.com/actions/attest-build-provenance |
| `gh attestation verify` | https://cli.github.com/manual/gh_attestation_verify |
| `gh release create`（`--draft`、`--prerelease`、`--verify-tag`、`--notes-file`） | https://cli.github.com/manual/gh_release_create |
| `contents: write` でリリースを作れる | https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax |
| `GITHUB_TOKEN` の出来事は、新しいワークフローを起こさない | https://docs.github.com/en/actions/concepts/security/github_token |
| 変えられないリリース | https://github.blog/changelog/2025-10-28-immutable-releases-are-now-generally-available/ 、https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases |
| `GITHUB_SHA`、`GITHUB_REF_NAME` | https://docs.github.com/en/actions/reference/workflows-and-actions/variables |
| Issue に添付できる大きさ（zip は 25 MB） | https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/attaching-files |
| Semantic Versioning のくらべ（10 章・11 章） | https://semver.org/spec/v2.0.0.html |
| `semver` の `cmp_precedence` | https://docs.rs/semver/1.0.28/semver/struct.Version.html |
| `CARGO_PKG_VERSION`、組み立てのスクリプトの `rustc-env` | https://doc.rust-lang.org/cargo/reference/environment-variables.html 、https://doc.rust-lang.org/cargo/reference/build-scripts.html |
| `ureq` 3.5.2、`minreq` 3.0.0、`attohttpc` 0.32.0、`zip` 9.9.0、`flate2` 1.1.11、`semver` 1.0.28 の版・ライセンス・日付 | crates.io（`https://crates.io/api/v1/crates/<名前>`）と、それぞれのレポジトリの README |
| WinHTTP は `unsafe` で呼ぶ | https://microsoft.github.io/windows-docs-rs/doc/windows/Win32/Networking/WinHttp/fn.WinHttpOpen.html |
| Artifact Signing（個人は米国とカナダだけ）、署名の方法と費用、SmartScreen | https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart 、https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options 、https://azure.microsoft.com/en-us/pricing/details/artifact-signing/ 、https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation |

## 13. 確かめていないこと

| 番号 | こと | 確かめ方 |
|---|---|---|
| U-R1 | SteamVR が動いているあいだに `vrpathreg` で登録したとき、SteamVR が終わるときに登録を消さないか（2.4） | 11.2 の 3 |
| U-R2 | 同じ名前（`openut`）のドライバーが 2 つ登録されたときの SteamVR の動き（2.2。古い登録を外すので、起きない形にした） | 調べなくてよい（起きない形にした） |
| U-R3 | GUI のサブシステムで、`AttachConsole` の出力と、パイプ・ファイルへの出力（1.4） | `release.yml` の 6.4 と、11.2 の 6 |
| U-R4 | 既定のターミナルが Windows Terminal のとき、いまの `FreeConsole` の見え方（1.1。試し用のログ監視の形だけに残る） | 調べなくてよい（通常のビルドは GUI のサブシステムにする） |
| U-R5 | zip を展開したときの Mark of the Web と SmartScreen の出方（10 章の 5） | 11.2 の 1 |
| U-R6 | ドングルの記録の縮み方（5.3。1 つの記録で測っただけ） | 実装で、手元の記録で測る |
| U-R7 | `calibration.json` に、SteamVR のプレイエリアの識別番号が入っているか（5.1） | 実装で、`src/run/calibration.rs` の形を読む。入っていなければ、あとで束に足せる |
| U-R8 | `ring` のライセンスの文を、`package-licenses.mjs` が見つけられるか（4.7） | REL-4 の組み立て |
