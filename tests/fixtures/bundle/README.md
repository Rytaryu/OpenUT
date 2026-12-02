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

VIVE Hub のサーバーのログとのずれ: 記録ファイルの切り替えのたびに出る短い喪失（調査の記録の 5 章。切り替えのあとの最初の 1 行だけが 301 になる）で合わせた。その 301 の行の時刻から見て、VIVE Hub の `Pose status is changed`（状態 4）の行は、300 で 0.27〜0.38 秒早く、304 で 0.52〜0.55 秒遅く、309 で 0.37〜0.49 秒遅い（10 回）。トラッカーごとに時計が違い、台のあいだで 1 秒近くずれる。ドングルを通る時間を含むので、時計のずれだけの値ではない。

## 4. `pose_tracking_status` に出た値

| 値 | 300 | 304 | 309 | 出た場面 |
|---|---|---|---|---|
| 200 | 614,172 | 484,695 | 556,293 | 追跡中 |
| 300 | 2,115 | 671 | 7,650 | 起動してから最初に追跡が始まるまで（`MapState` が `MAP_EXIST`、`map_stable` が 0 のあいだ） |
| 301 | 7,294 | 30,852 | 12,072 | 喪失 |

201 は、今回の束には出なかった。

## 5. ファームウェアの版

決められなかった。束の `sys_log` に `FW version: 0x09` と `version: 0812.0816.0821(APP)` の行があるが、どちらが VIVE Hub の画面に出る版にあたるかを確かめていない。
