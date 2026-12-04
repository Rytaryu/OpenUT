# 束の `tracking_log/debug*.csv` の形（LK-1 の前に要るもの）

`docs/design/loss-kinds.md` の 6.1 で、PM がオーナーの PC の束から取り出すと決めたもの。2026-12-03 の未明に集めた 3 台の束（オーナーの PC の `C:\UTLogs\20261203_014218`。トラッカーは adb のシリアル番号の末尾で 300・304・309 と呼ぶ）を読んだ。シリアル番号、無線のアドレス、位置の値は入れていない。調べ方と、ここにない数字は `docs/research/findings-2026-12-03-night.md` の 7 章。

## 1. 見出しの行

3 台、どのファイルも同じ（見出しの行の SHA-256 の先頭が同じ）。180 列。区切りは `,`。見出しは 1 行。**データの行は、末尾に `,` が付いていて 181 欄になる**（最後の欄は空）。シリアル番号などは入っていない。

```
FrameID,Timestamp,ENQTS(ms),SYS_ENQTS,Duration(ms),track_t(ms),ud_kf,reloc_t,TimeProfile,map_stable,CV_predict_pose_x (mm),CV_predict_pose_y,CV_predict_pose_z,CV_predict_yaw,CV_predict_pitch,CV_predict_roll,CV_pose_x (mm),CV_pose_y,CV_pose_z,CV_Yaw,CV_Pitch,CV_Roll,IMU_pose_x,IMU_pose_y,IMU_pose_z,IMU_Yaw,IMU_Pitch,IMU_Roll,IMU_State,ERROR_Q,ERROR_T,Grad_Err_Q,Grad_Err_T,FOV,FOV[0],FOV[1],cache_num,mvpLocalp,mvpLocalkf,allMPs,KFExt,NoMP,IDRef,MpIsBad,MpIsExt,updatecont,PRE,PRE[0],PRE[1],MORE,MORE_t,MORE[0],MORE[0]_t,MORE[1],MORE[1]_t,SW,SW_t,SW[0],SW[0]_t,SW[1],SW[1]_t,UD[1]_t(ms),RefMp[0],RefMp[1],AddKF,RefMatches[0],RefMatches[1],ImuVel,CVVel,inlier,inlier[0],inlier[1],outlier,out_rate,perr_mean,perr_stdev,perr_mean+N*stdev,MONO[0],MONO[1],Blur,imuQ,imuT,bad_kf,KFCount,bad_mp,cur_KF_ID,WEAK0,WEAK1,OPT_State_in,OPT_State_out,OPT_Updating,pose_state,pose_tracking_status,Predict,TrackingState,IMU_handle,MapState,Saving,Score,Exp[0],Gain[0],CurLuma[0],Exp[1],Gain[1],CurLuma[1],gravity_w(x),gravity_w(y),gravity_w(z),gravity_score,RelocTime,RelocCam,InsertCam,RelocSingle(us),RelocA,A_inlier,RelocB,B_inlier,RelocC,C_inlier,RelocUseIMU,reloc_rejected,relocby_assist,reloc_success_total,PreType,ConfidenceAll,unstableInlier[0],stableInlier[0],unstableInlier[1],stableInlier[1],jittermode,HMD_static,TWCI_x,TWCI_y,TWCI_z,CVW_pose_x,CVW_pose_y,CVW_pose_z,CVW_Yaw,CVW_Pitch,CVW_Roll,nkb,nka,St,MinorSt,inRS,Cam0DriverUs,Cam1DriverUs,CamDiffDriverUs,Cam0PlayerUs,Cam1PlayerUs,CamDiffPlayerUs,Pc2PlayerLatency,Player2TrackingLatency,InSmallMove,SmallMoveCnt,non_level_0_points,align_success,align_fail,Far_inlier,Far_inlier[0],Far_inlier[1],acc_of,acc_max,BA_nan,CCsize[0],CEndr[0],CCsize[1],CEndr[1],MCsize[0],MEndr[0],MCsize[1],MEndr[1],SCsize[0],SEndr[0],SCsize[1],SEndr[1],cur_map_id,Level0OnlyInlier,Level0OnlyOutlier,Level0OnlyAlignFail
```

- 9 列目の `TimeProfile` は、`[0]Track4: 19.306 [1]LMFramePredict: 0.181 …` のような、空白で区切った文字列（`,` は入っていない）。
- `MapState` は数ではなく文字列（今回出たのは `MAP_REUSE_OK` と `MAP_EXIST`）。
- 位置の列は `CV_pose_x (mm)`（この列だけ名前に単位が付く）、`CV_pose_y`、`CV_pose_z`、`IMU_pose_x`、`IMU_pose_y`、`IMU_pose_z`。単位はミリメートル。向きは `CV_Yaw`・`CV_Pitch`・`CV_Roll`、`IMU_Yaw`・`IMU_Pitch`・`IMU_Roll`。
- カメラごとの列は `Exp[0]`・`Gain[0]`・`CurLuma[0]`、`Exp[1]`・`Gain[1]`・`CurLuma[1]`（`inlier[0]` と同じ `[0]`・`[1]` の形）。

## 2. ファイル名と数

- 置き場所は、束の中の `data/hdlog/tracking_log/` と `data/hdlog/tracking_log_backup/`。**いまの起動の分が `tracking_log/`、1 つ前の起動の分が `tracking_log_backup/`**（今回の 304 と 309 は、束を作る前にトラッカーの中のトラッキングのプロセスが落ちて起動し直していたので、夜の分が `tracking_log_backup/` に入っていた。304 の `tracking_log/debug.csv` は 0 バイト）。
- 名前は、書いている途中のものが `debug.csv`、切り替えが済んだものが `debug_<数>_<数>.csv`（例: `debug_22579_635473.csv`。前の数は、起動からの秒数と読める。未確認）。ファイル名にシリアル番号は入っていない。
- **切り替えは 100,000 行ごと**（約 65 分 23 秒。毎秒約 25.5 行）。切り替えの前後で、行の時刻が約 1.06 秒あく（ふだんは約 39 ms）。
- 1 台あたり 6〜7 ファイル（2 晩分）。切り替えの済んだファイルは 112〜117 MB、100,000 行。

| トラッカー | ファイルの数（0 バイトを除く） | 行の数の合計 |
|---|---|---|
| 300 | 7 | 623,581 |
| 304 | 6 | 516,218 |
| 309 | 7 | 576,015 |

## 3. `SYS_ENQTS` の形

日時の文字列。年はない。`月-日 時:分:秒.ミリ秒`。例（300 の `tracking_log/debug.csv` の最初の 3 行）:

```
12-03 01:00:49.734
12-03 01:00:49.773
12-03 01:00:49.812
```

VIVE Hub のサーバーのログとのずれ: 記録ファイルの切り替えのたびに出る短い喪失（調査の記録の 5 章。切り替えのあとの最初の 1 行だけが 301 になる）で合わせた。その 301 の行の時刻から見て、VIVE Hub の `Pose status is changed`（状態 4）の行は、300 で 0.27〜0.38 秒早く、304 で 0.46〜0.55 秒遅く、309 で 0.37〜0.49 秒遅い（10 回）。トラッカーごとに時計が違い、台のあいだで 1 秒近くずれる。ドングルを通る時間を含むので、時計のずれだけの値ではない。

## 4. `pose_tracking_status` に出た値

| 値 | 300 | 304 | 309 | 出た場面 |
|---|---|---|---|---|
| 200 | 614,172 | 484,695 | 556,293 | 追跡中 |
| 300 | 2,115 | 671 | 7,650 | 起動してから最初に追跡が始まるまで（`MapState` が `MAP_EXIST`、`map_stable` が 0 のあいだ） |
| 301 | 7,294 | 30,852 | 12,072 | 喪失 |

201 は、今回の束には出なかった。

## 5. ファームウェアの版

決められなかった。束の `sys_log` に `FW version: 0x09` と `version: 0812.0816.0821(APP)` の行があるが、どちらが VIVE Hub の画面に出る版にあたるかを確かめていない。

## 6. `tombstones/` の記録の形（LK-6 の前に要るもの）

`docs/design/loss-kinds.md` の K-0 の (b) のために、PM が 2026-12-05 に、オーナーの PC の束（11/29 の未明に取り出した 309 と、12/3・12/5 の未明に取り出した 304 の `filelist.txt`）を読んだ。シリアル番号などは入れていない。下の例は、形だけを写した作り物の値。

- 置き場所は、束の中の `data/hdlog/tombstones/`。入っているのは、`filelist.txt` と、`tombstone_NN`（`NN` は 2 桁の数。00 から）。1 台に 3〜6 個あった。1 個は 0.9〜1.3 MB、12,000〜15,500 行のテキスト。
- **束の中のファイルの更新時刻は、束を作った時刻**で、落ちた時刻ではない（使わない）。
- **番号の順は、時刻の順ではない**（古い番号から上書きされる形と読める。未確認）。

### 6.1 `filelist.txt`

トラッカーの中の記録のフォルダーを `ls -la` した出力。記録のほかに、束には入っていない `logcat.txt.N` と、フォルダーの行がある。

```
total 52208
drwxrwx--x  6 system system    4096 2026-01-02 03:04 .
-rw-------  1 root   system 1106081 2026-01-02 03:04 logcat.txt.6
-rw-------  1 system system 1229457 2026-01-01 01:17 tombstone_00
-rw-------  1 system system  960782 2026-01-02 02:38 tombstone_01
```

- 記録の行は、空白で区切った 8 欄: 権限、数、持ち主、グループ、大きさ（バイト）、日付（`YYYY-MM-DD`）、時刻（`HH:MM`。秒はない）、名前（`tombstone_NN`）。
- **日付と時刻は、記録を書いた時刻**（トラッカーの時計。地方時。年つき。分まで）。12/3 01:52:27 に落ちた 304 の記録は、`2026-12-03 01:52` だった。
- 時計が合っていない日付（1970 年など）の行が、`logcat.txt.N` にはあった。記録の行にも出うるものとして読む（読めない・ありえない日付の行は、その記録だけ使わない）。

### 6.2 `tombstone_NN`

Android 7.1.2 の形。最初の 6 行は次の形で、**落ちた時刻の行はない**。

```
*** *** *** *** *** *** *** *** *** *** *** *** *** *** *** ***
Build fingerprint: '<文字列>'
Revision: '0'
ABI: 'arm64'
pid: 481, tid: 743, name: SLAM_LocalMap  >>> /system/vendor/bin/horusd <<<
signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x1960
```

- 5 行目: `pid: <数>, tid: <数>, name: <スレッドの名前>  >>> <プロセスの実行ファイル> <<<`。中身を読んだ 6 個（309）は、どれも `/system/vendor/bin/horusd`（トラッカーの中のトラッキングのプロセス）。スレッドの名前は `SLAM_LocalMap` が 5 個、`SLAM_Main_0` が 1 個。
- 6 行目: `signal <数> (<名前>), code <数> (<名前>), fault addr 0x<16 進>`。読んだ 6 個は、どれも `signal 11 (SIGSEGV)`（`code` は、1 の `SEGV_MAPERR` が 3 個、2 の `SEGV_ACCERR` が 3 個）。
- そのあとに、レジスターの値、`backtrace:`、`stack:`、`memory near …` の節が続く。
- 終わりのほうに、`--------- tail end of log system` のような見出しの行があり（1 個の記録に 2 つ）、そのあとにログの写しが続く。写しの行の先頭は `MM-DD HH:MM:SS.mmm`（年はない。`SYS_ENQTS` と同じ形）。**最後の行の時刻が、落ちた時刻にいちばん近い**（1 個で確かめた: `filelist.txt` が `22:38` の記録の、最後の行は `22:38:36.411`）。写しの行には、姿勢の値が入っているものがある（切り出しを入れるときは、見出しの 6 行と、時刻だけにした行にする）。
- LK-6 が時刻を読む順の案: (1) `filelist.txt` の記録の行（年つき、分まで）。(2) 記録の中の、ログの写しの最後の行（年は (1) か `--date` から補う。ミリ秒まで）。(1) だけでも、`crash.window_s`（仮 30 秒）の判定には、分の幅（0〜59 秒）を足して使える。どちらを使うかは、設計担当が決める。
