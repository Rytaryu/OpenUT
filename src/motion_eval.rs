//! Coordinate-free, deterministic offline evaluation of motion recordings.

mod comparison;
mod dense;
mod long;
mod losses;
mod parallel;
mod prior;
mod prior_diagnostics;
mod refit;
mod replay;
mod report;
mod returns;
mod runaways;
mod select;

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;

use openut_space::estimate::{Gate, Method, Params, StandbyMethod};

pub use dense::{DenseSettings, Range, Segment, Skip};
pub use long::{LongSettings, Unseen};
pub use report::Report;
pub use select::{GridWindow, Rejected, select_windows};

pub const USAGE: &str = "openut motion eval PATH... [--json] [--jobs N] [--set NAME=VALUE]... [--variant NAME=METHOD[,gate=VALUE][,NAME=VALUE]...]... [--intervals] [--together] [--cv] [--prior chain|cyclic] [--prior-swap] [--runaways] [--long] [--losses] [--returns] [--dense SECONDS [--lengths SECONDS,...] [--together-feet] [--segment NAME=NIGHT:FROM-TO]... [--skip NIGHT:FROM-TO[:SLOT]]...] [--refit NIGHT:SECONDS:PART:dx/dy/dz:rx/ry/rz]...";
pub const REFIT_HELP: &str = "--refit NIGHT:SECONDS:PART:dx/dy/dz:rx/ry/rz で、指定した部位のトラッカーの着け替えを合成します。NIGHT は PATH の順に1から数え、SECONDS は記録の開始からの秒数（0以上）、PART は torso、left、right です。\n位置のずれ dx/dy/dz は cm、回転角 rx/ry/rz は度で、トラッカーの座標で指定します。回転は右ねじの向きで、R = Rz(rz)·Ry(ry)·Rx(rx) とします。\n繰り返し指定できます。時刻の順に適用し、同じ時刻では引数の順に適用します。2回目以降のずれと回転はそれまでの変換後の座標で指定します。\nすべての評価モードで使え、すべての方式へ同じ変換を適用します。--set と --variant の中では指定できません。\n指定時刻に部位が決まっているトラッカーを対象とし、その記録の終わりまで適用します。指定時刻に部位が決まっていなければエラーです。\n開始5秒前から終わりまでに変換時刻が入る評価区間は、集計から外して数だけを出します。\n--intervals と併用した場合、着け方の集計は type=fit の JSONL 行として区間の後ろに出します。\n--losses と --runaways は人工の喪失区間を作らないため、着け方の誤差の一覧は空になります。";
pub const RUNAWAYS_HELP: &str = "--runaways で走り出しと止めへの入りの一覧、方式ごとの検知と取り違えの見込みを出力します（--intervals、--together、--cv とは併用できません）。\n正解の距離は --set runaway_label_far_m=3.0 で指定でき、--variant 内では指定できません。\n止めごとに、途中の喪失の回数、使えるモデルがなく位置を止めていた秒数とそのあいだの HMD からの距離の中央値、追跡に戻ったときの位置の差、学習を破棄したかも出力します。\n夜、トラッカー、方式ごとに、渡した位置が HMD から 2.0 m、2.5 m を超えていた秒数と、HMD からの距離の最大も出力します。方式が「-」の行（--json では variant が null）は、ドングルの位置です。";
pub const LONG_HELP: &str = "--long で、最長 15 分隠した場合の評価を出力します（--together、--cv、--runaways、--losses とは併用できません）。10 分ごとに区間を始め、1 台だけ（one）、足首の 2 台（feet）、すべてのトラッカー（all）を別々に隠します。\n部位と姿勢ごとに、誤差が 10 cm 以下だった時間の割合、30 cm を超えた時間の割合、1 m を超えた秒数、隠してからの時間ごとの誤差、区間の終わりの誤差、トラッカーがじっとしているあいだに推定の位置が動いた量を集計します。姿勢は HMD の高さで low、sit、stand に分け、HMD を使えない時間は unknown に入れます。\n--intervals も指定すると、集計表の代わりに、区間で隠したトラッカーごとに 1 行の JSON を出力します（JSON Lines）。\n--set で long_step_s（区間を始める間隔、既定 600 秒）、long_max_s（区間の最長、既定 900 秒）、long_learn_s（区間を始めるまでの学習の時間、既定 300 秒）、long_truth_guard_s（正しい位置が分からない姿勢のあと、誤差を数えない時間、既定 5 秒）、posture_low_m（low と sit の境、既定 0.8 m）、posture_stand_m（sit と stand の境、既定 1.4 m）を指定できます。--variant 内では指定できません。\n--variant 内では unseen=low、unseen=sit、unseen=stand（その姿勢の時刻を学習に使わない）と yaw_drift=度/分（隠したトラッカーの向きを、鉛直の軸まわりに一定の速さで回す。0〜60）を指定できます。\n--variant 内では standby_s=秒（60〜840）も指定できます。隠してからこの秒数がたつとトラッカーがスタンバイに入って切れ、位置だけでなく向きも届かなくなる場合を評価します。既定の 0 では切れません。\nスタンバイのあとの位置と向きの求め方は、standby=hold（直前の値で止める、既定）、standby=follow（HMD の水平の位置と向きに合わせて動かし、高さは胴だけ HMD の高さの変化に合わせる）、standby=ridge（HMD とほかのトラッカーからリッジ回帰で求める）の 3 つです。standby=ridge は METHOD が ridge の方式で指定してください。HMD を使えないとき、使える学習結果がないとき、入力が学習した範囲の外にあるときは、直前の値で止めます。\nstandby_s を指定した方式では、スタンバイのあとの時間だけの誤差と、正しい向きとの差（度）も集計します。スタンバイのあとの時間は位置の求め方の内訳に含めません。";
pub const DENSE_HELP: &str = "--dense SECONDS で、記録の初めから SECONDS 秒（1〜30）ごとに始まる区間を喪失に見立てて評価します（--long、--cv、--runaways、--losses とは併用できません）。区間は重なります。どの方式も同じ区間で比較します。\n--lengths で区間の長さを 0.6、3、10、30、90 秒から選びます。既定は 10,30 です。\n区間ではトラッカーを 1 台ずつ隠します（one）。--together を指定すると、すべてのトラッカーを隠した評価（all）を追加します。--together-feet を指定すると、足首の 2 台を隠した評価（feet）を追加します。胴のトラッカーが決まる前に始まる区間では feet の評価を行わず、数だけを出力します。\n集計表では区間を部位、動き、novel、posture などで分けます。\nnovel は区間の姿勢を区間が始まるまでに学習していたかを表します。学習した姿勢から離れている度合い（てこ比）が novel_lev 以下の時間が 90% 以上なら in、novel_lev を超える時間が 50% 以上なら out、どちらでもなければ edge です。区間の始まりで推定のモデルを使えなければ none です。novel_lev は --set で指定できます（既定 8）。\nposture は区間の中でいちばん長かった姿勢です。HMD の高さで low、sit、stand に分け、HMD を使えない時間は unknown に入れます。--set で posture_low_m（low と sit の境、既定 0.8 m）と posture_stand_m（sit と stand の境、既定 1.4 m）を指定できます。\n--segment NAME=NIGHT:FROM-TO で、記録の範囲に名前を付けます。長さの半分以上がこの範囲に入る区間は、ほかの区間と分けて集計します。\n--skip NIGHT:FROM-TO で、記録された位置が正しくない範囲を指定します。この範囲に重なる区間は集計せず、数だけを出力します。末尾に :SLOT を付けると、そのトラッカーの区間だけを除きます。SLOT は表の tracker の / の前の文字です。\nNIGHT は PATH の順番（1 から）、FROM と TO は記録の始まりからの秒数です。--segment と --skip は繰り返して指定できます。\n集計表には区間の数、区間の始まりがある 5 分の枠の数、区間の終わりの誤差、誤差が 10 cm 以下だった時間と 30 cm を超えた時間の割合、終わりの誤差が位置の固定より 10 cm 以上大きい区間の割合を出力します。\n--intervals も指定すると、集計表の代わりに、区間で隠したトラッカーごとに 1 行の JSON を出力します（JSON Lines）。各行には --dense を付けないときの項目に加えて、set（隠し方）、part（部位）、novel、segment、posture、block（区間の始まりがある 5 分の枠の番号。0 から）があります。位置の固定と各方式には over_30 と within_10（%）を追加します。\nridge・gate=turn で ood_mix=1 または 2 を指定した方式では、lev_max と mix_l も出力します。lev_max は実際に混ぜた姿勢で求めたてこ比の最大です。mix_l は喪失直前の位置を混ぜる重み（0〜1）を、実際に混ぜた姿勢だけで平均した値です。混ぜた姿勢がない区間は、どちらも null です。\nridge・gate=turn で leg=1 の方式では、ood_mix の値によらず脚の誤差の見込み（s_k_m、m）と、脚の形を使った時間の割合（leg_used、%）を出力します。\n--variant 内では unseen=low、unseen=sit、unseen=stand（その姿勢の時刻を学習に使わない）を指定できます。";
pub const HELP: &str = "動きの記録を再生し、喪失中の位置推定と位置の固定を比較します。座標は出力せず、入力を書き換えません。PATHにはJSONL、gzipで圧縮した記録、またはセッションのフォルダーを指定します。複数のPATHは別々の記録として再生します。\n--jobs N で方式と夜の組を N スレッドで並列に評価します（既定は 1）。結果の順序と内容は変わりません。\n--json で集計結果をJSONで出力します。\n--set NAME=VALUE ですべての方式に共通の仮の値を指定します。\n--variant NAME=METHOD[,gate=VALUE][,NAME=VALUE]... で比較する方式を指定します。繰り返して指定できます。先頭の NAME には英数字と _ を使い、方式ごとに別の名前を付けます。METHOD は joint または ridge、gate は score または turn です。--variant 内の値を --set より優先します。\n角度は turn_torso_deg（胴、既定 5°）、turn_foot_deg（足首、既定 10°）、turn_undecided_deg（部位未決、既定 10°）で指定します。--set と --variant 内で 0〜180° の値を指定でき、小数も使えます。\nturn_deg は 3 つを同じ角度にする別名です。書いた順に適用し、同じ名前の重複はエラーです。以前の ridge,gate=turn と比較するときは turn_deg=10 を指定してください。\n--intervals で集計表の代わりに区間ごとの JSON Lines を出力します。各方式の turn_deg はその区間で使った角度、turn_s はその角度に届くまでの秒数です。\nswitches は推定に使う組を切り替えた回数です。model_swaps は、推定に使うモデルがリッジ回帰と参照ごとの関節モデルのあいだで切り替わった回数です。swap_cm は、model_swaps で数えた切り替わりの時点で、直前に出力した位置と新しいモデルの予測位置がどれだけ離れていたかの最大値（cm）です。model_swaps が 0 の区間では swap_cm は null です。比較表の「行き来」は model_swaps の回数です。\n--together で他の OpenUT トラッカーも同時に隠した評価を追加します。\n--cv で夜ごとの交差検証を行います。1つの PATH を1夜として扱います。PATH が3つ以上、--variant が2つ以上必要です。\nリッジ回帰の評価では、--prior chain で各 PATH を1夜として渡した順に並べ、部位ごとに保存条件を満たす過去の夜から最新の学習記録を使います。最初の夜は記録なしです。\n--variant sum=ridge,fit_watch=1,prior_form=2 を指定すると、前の夜までの学習記録を、トラッカーの着け方と HMD の高さの段ごとに足し合わせます。prior_bin_cap で段ごとの件数の上限（既定 3000）を変えられます。\n--prior cyclic は過去に条件を満たす夜がない部位で、最後の夜から逆順に記録を選びます。未来の夜の記録を使うため、実際のランタイムより良い結果になる場合があります。夜が3つ以上あるときは chain を使ってください。\n--prior-swap は --prior と一緒に指定し、学習記録の左足と右足を入れ替えます。\n--variant ridge_np=ridge,gate=turn,prior=0 で、学習記録を使わない方式を比較に追加できます。\n--prior を指定した場合だけ、夜・方式ごとの部位が決まるまでの秒数、未決の理由、変更回数と、トラッカーごとの記録の使用状況を表示します。確認で拒否した記録は誤差 r_p（cm）も表示します。--intervals も指定すると、part（区間の始まりの部位）、prior（used の組で学習記録を使用）、hip（同じ組で腰の座標の特徴を使用）を追加します。prior と hip は区間で最初に推定に使った組の値です。used が ridge でない区間では途中でリッジ回帰を使っても両方 false です。座標は出力しません。\n--set または --variant 内の ood_mix で、範囲外の予測の混ぜ方を指定できます。0は従来の推定（既定）、1はリッジ回帰と関節モデルなどの予測、2はリッジ回帰と喪失直前の位置を混ぜます。gate=turn の方式だけで働きます。誤差の重みを学ぶ見本が300組たまるまでは、従来の推定を使います。\nmix_gain はてこ比に応じた誤差の増え方（既定0.3、0〜100）、mix_range は範囲から外れた量の重みの基準（既定0.1、0より大きい値）、mix_offset_tau_s は始まりのオフセットの時定数（秒、既定1、0以上）です。mix_joint=1 で関節モデルの予測を3つ目に加えます（既定0、ood_mix=2 が必要）。mix_hold=0 では、使える関節モデルがあるときは喪失直前の位置を混ぜません（既定1、ood_mix=2 と mix_joint=1 が必要）。\n--variant を付けない評価の既定は joint,gate=score です。ランタイムの既定 ridge,gate=turn とは異なります。";
pub const LOSSES_HELP: &str = "--losses で、記録にある実際の喪失を 1 回ずつ一覧にします（--long、--dense、--intervals、--together、--cv、--runaways とは併用できません）。対象は追跡中に始まった 10 秒以上の喪失で、追跡に戻らずに終わったものも含みます。\n一覧には、喪失の長さ、終わり方（recovered は追跡への復帰、state3 は状態 3、gap は姿勢の 1 秒以上の途切れか再接続、end は記録の終わり）、ほかのトラッカーも喪失していた時間、姿勢ごとの時間、復帰したときの向きの差（yaw_deg は鉛直の軸まわり、tilt_deg は残りの傾き）、復帰したときの位置の差（hold_cm は位置の固定、recover_cm は各方式の推定）、位置の求め方ごとの時間などを出力します。値が分からない欄は、表では -、JSON では null です。\n--json では、ridge・gate=turn で ood_mix が 0 以外か、leg または torso_est が 1 の方式に、復帰直前の推定に使った値を追加します。喪失直前に記録された位置の重み（end_mix_l）、てこ比（end_lev）、位置の誤差の見込み（end_s_cm、cm）です。\n復帰したときの向きの差は、喪失の長さごとに中央値と最大を集計します。HMD から 2.5 m を超えた位置に復帰した回と、60 秒未満の喪失で向きが 8° を超えて変わった回は、誤った位置に復帰した見込みとして別に数え、中央値と最大に入れません。\n5 分以上の喪失からは、喪失が 15 分続いた場合の鉛直の軸まわりの向きのずれを、多めと少なめの 2 通りに見積もります。多めの値は、復帰したときの差のすべてが時間に比例して増えると仮定します。少なめの値は、10〜60 秒の喪失の中央値 b を長さによらない差とし、b を超えた分だけが時間に比例して増えると仮定します。\n--set で loss_list_min_s（一覧に出す喪失の最短の長さ、既定 10 秒、0〜900）と、姿勢の境 posture_low_m、posture_stand_m（--long と同じ）を指定できます。loss_list_min_s を変えても、長さごとの集計と見積もりは変わりません。--variant 内では指定できません。";
const READ_ERROR: &str = "動きの記録を読めませんでした。";
const WRITE_ERROR: &str = "評価結果を表示できませんでした。";
const VARIANT_ERROR: &str = "比較する方式の名前、方式、設定値を確認できませんでした。openut motion eval --help で指定方法を確認してください。";

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: String,
    pub method: Method,
    pub gate: Gate,
    pub params: Params,
    pub runaway: bool,
    /// Offline evaluation only: poses in this posture train nothing.
    pub unseen: Unseen,
    /// Offline evaluation only: degrees per minute that a hidden tracker's
    /// reported orientation turns around the vertical axis.
    pub yaw_drift: f64,
    /// Offline evaluation only: seconds until a hidden tracker goes to standby
    /// and its orientation stops arriving too. 0 leaves it connected.
    pub standby_s: f64,
    /// How a tracker in standby gets its position and rotation.
    pub standby: StandbyMethod,
    pub overrides: BTreeMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub jobs: usize,
    pub paths: Vec<PathBuf>,
    pub json: bool,
    pub params: Params,
    pub runaway: bool,
    pub overrides: BTreeMap<String, String>,
    pub variants: Vec<Variant>,
    pub intervals: bool,
    pub together: bool,
    pub cv: bool,
    pub prior: Option<PriorMode>,
    pub prior_swap: bool,
    pub runaways: bool,
    pub runaway_label_far_m: f64,
    pub long: bool,
    pub losses: bool,
    pub returns: bool,
    /// Its posture bounds also apply to `--losses` and `--dense`.
    pub long_settings: LongSettings,
    pub loss_list_min_s: f64,
    pub dense: Option<DenseSettings>,
    pub refits: Vec<refit::Spec>,
    pub(crate) resolved_refits: Vec<refit::Resolved>,
    pub(crate) evaluation_night: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriorMode {
    Chain,
    Cyclic,
}

impl Options {
    fn comparison(&self) -> bool {
        !self.variants.is_empty()
            || self.intervals
            || self.together
            || self.cv
            || self.prior.is_some()
    }

    fn default_variant(&self) -> Variant {
        Variant {
            name: "joint".to_owned(),
            method: Method::Joint,
            gate: Gate::Score,
            params: self.params.clone(),
            runaway: self.runaway,
            unseen: Unseen::None,
            yaw_drift: 0.0,
            standby_s: 0.0,
            standby: StandbyMethod::Hold,
            overrides: self.overrides.clone(),
        }
    }
}

/// Records a setting for the report. `turn_deg` replaces all three part angles,
/// so part angles written before it no longer apply and must not be reported.
fn record_override(overrides: &mut BTreeMap<String, String>, name: &str, value: &str) {
    if name == "turn_deg" {
        for part in ["turn_torso_deg", "turn_foot_deg", "turn_undecided_deg"] {
            overrides.remove(part);
        }
    }
    overrides.insert(name.to_owned(), value.to_owned());
}

fn parse_variant(value: &str, options: &Options) -> Result<Variant, String> {
    let error = || VARIANT_ERROR.to_owned();
    let mut fields = value.split(',');
    let (name, method) = fields
        .next()
        .and_then(|v| v.split_once('='))
        .ok_or_else(error)?;
    if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return Err(error());
    }
    let mut variant = options.default_variant();
    variant.name = name.to_owned();
    variant.method = match method {
        "joint" => Method::Joint,
        "ridge" => Method::Ridge,
        _ => return Err(error()),
    };
    let mut local = BTreeMap::new();
    for field in fields {
        let (name, value) = field.split_once('=').ok_or_else(error)?;
        if local.insert(name.to_owned(), value.to_owned()).is_some() {
            return Err(error());
        }
        match name {
            "runaway_label_far_m" => return Err(error()),
            "unseen" if options.long || options.dense.is_some() => {
                variant.unseen = Unseen::parse(value).ok_or_else(error)?;
            }
            "yaw_drift" if options.long => {
                variant.yaw_drift = value
                    .parse()
                    .ok()
                    .filter(|value| (0.0..=60.0).contains(value))
                    .ok_or_else(error)?;
            }
            "standby_s" if options.long => {
                variant.standby_s = value
                    .parse()
                    .ok()
                    .filter(|value| *value == 0.0 || (60.0..=840.0).contains(value))
                    .ok_or_else(error)?;
            }
            "standby" if options.long => {
                variant.standby = match value {
                    "hold" => StandbyMethod::Hold,
                    "follow" => StandbyMethod::Follow,
                    "ridge" => StandbyMethod::Ridge,
                    _ => return Err(error()),
                };
            }
            "gate" => {
                variant.gate = match value {
                    "score" => Gate::Score,
                    "turn" => Gate::Turn,
                    _ => return Err(error()),
                };
            }
            "runaway" => {
                variant.runaway = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err(error()),
                };
            }
            _ => variant.params.set(name, value).map_err(|_| error())?,
        }
        record_override(&mut variant.overrides, name, value);
    }
    variant.params.validate().map_err(|_| error())?;
    Ok(variant)
}

pub fn parse_args(args: impl Iterator<Item = OsString>) -> Result<Option<Options>, String> {
    let mut options = Options {
        jobs: 1,
        paths: Vec::new(),
        json: false,
        params: Params::tracking_defaults(),
        runaway: false,
        overrides: BTreeMap::new(),
        variants: Vec::new(),
        intervals: false,
        together: false,
        cv: false,
        prior: None,
        prior_swap: false,
        runaways: false,
        runaway_label_far_m: 3.0,
        long: false,
        losses: false,
        returns: false,
        long_settings: LongSettings::default(),
        loss_list_min_s: losses::LIST_MIN_DEFAULT_S,
        dense: None,
        refits: Vec::new(),
        resolved_refits: Vec::new(),
        evaluation_night: None,
    };
    let args: Vec<_> = args.collect();
    if args.len() == 1 && (args[0] == "--help" || args[0] == "-h") {
        return Ok(None);
    }
    let mut args = args.into_iter();
    let mut operands = false;
    let mut jobs_seen = false;
    let mut variants = Vec::new();
    let mut set_names = BTreeSet::new();
    let mut dense = dense::Arguments::default();
    let setting_error = || "推定の設定名または設定値を確認できませんでした。".to_owned();
    while let Some(arg) = args.next() {
        if operands {
            if arg.is_empty() {
                return Err(USAGE.to_owned());
            }
            options.paths.push(arg.into());
        } else if arg == "--" {
            operands = true;
        } else if arg == "--jobs" && !jobs_seen {
            let value = args.next().ok_or_else(|| USAGE.to_owned())?;
            let value = value.to_str().ok_or_else(|| USAGE.to_owned())?;
            options.jobs = value
                .parse::<usize>()
                .ok()
                .filter(|jobs| *jobs > 0 && value.bytes().all(|byte| byte.is_ascii_digit()))
                .ok_or_else(|| USAGE.to_owned())?;
            jobs_seen = true;
        } else if arg == "--json" && !options.json {
            options.json = true;
        } else if arg == "--runaways" && !options.runaways {
            options.runaways = true;
        } else if arg == "--long" && !options.long {
            options.long = true;
        } else if arg == "--losses" && !options.losses {
            options.losses = true;
        } else if arg == "--returns" && !options.returns {
            options.returns = true;
        } else if dense::Arguments::has(&arg) {
            dense.take(&arg, &mut args)?;
        } else if arg == "--intervals" && !options.intervals {
            options.intervals = true;
        } else if arg == "--together" && !options.together {
            options.together = true;
        } else if arg == "--cv" && !options.cv {
            options.cv = true;
        } else if arg == "--prior" && options.prior.is_none() {
            options.prior = Some(
                match args.next().as_deref().and_then(|value| value.to_str()) {
                    Some("chain") => PriorMode::Chain,
                    Some("cyclic") => PriorMode::Cyclic,
                    _ => return Err(USAGE.to_owned()),
                },
            );
        } else if arg == "--prior-swap" && !options.prior_swap {
            options.prior_swap = true;
        } else if arg == "--refit" {
            let value = args
                .next()
                .ok_or_else(|| refit::arguments::ERROR.to_owned())?;
            let value = value
                .to_str()
                .ok_or_else(|| refit::arguments::ERROR.to_owned())?;
            options.refits.push(refit::arguments::parse(value)?);
        } else if arg == "--variant" {
            let value = args.next().ok_or_else(|| USAGE.to_owned())?;
            variants.push(value.into_string().map_err(|_| VARIANT_ERROR.to_owned())?);
        } else if arg == "--set" {
            let value = args.next().ok_or_else(|| USAGE.to_owned())?;
            let value = value.to_str().ok_or_else(|| USAGE.to_owned())?;
            let (name, value) = value.split_once('=').ok_or_else(|| USAGE.to_owned())?;
            if !set_names.insert(name.to_owned()) {
                return Err("同じ設定を複数回指定できません。".to_owned());
            }
            if name == "runaway_label_far_m" {
                options.runaway_label_far_m = value
                    .parse::<f64>()
                    .ok()
                    .filter(|value| value.is_finite() && *value > 0.0)
                    .ok_or_else(setting_error)?;
            } else if name == losses::LIST_MIN {
                options.loss_list_min_s = value
                    .parse()
                    .ok()
                    .filter(|value| losses::LIST_MIN_RANGE_S.contains(value))
                    .ok_or_else(setting_error)?;
            } else if LongSettings::has(name) {
                options
                    .long_settings
                    .set(name, value)
                    .ok_or_else(setting_error)?;
            } else if name == "novel_lev" {
                dense.set_novel_lev(value).ok_or_else(setting_error)?;
            } else if name == "runaway" {
                options.runaway = match value {
                    "true" => true,
                    "false" => false,
                    _ => return Err("推定の設定値を確認できませんでした。".to_owned()),
                };
            } else {
                options
                    .params
                    .set(name, value)
                    .map_err(|_| setting_error())?;
            }
            record_override(&mut options.overrides, name, value);
        } else if arg.is_empty() || arg.to_string_lossy().starts_with('-') {
            return Err(USAGE.to_owned());
        } else {
            options.paths.push(arg.into());
        }
    }
    if options.paths.is_empty() {
        return Err(USAGE.to_owned());
    }
    if options
        .refits
        .iter()
        .any(|spec| spec.night > options.paths.len())
    {
        return Err(refit::arguments::ERROR.to_owned());
    }
    if options.prior_swap && options.prior.is_none() {
        return Err(USAGE.to_owned());
    }
    if options.runaways && (options.intervals || options.together || options.cv) {
        return Err(USAGE.to_owned());
    }
    if options.long && (options.together || options.cv || options.runaways) {
        return Err(USAGE.to_owned());
    }
    options.dense = dense.finish(options.paths.len())?;
    let dense = options.dense.is_some();
    if dense && (options.long || options.cv || options.runaways) {
        return Err(USAGE.to_owned());
    }
    if (options.losses && options.returns)
        || ((options.losses || options.returns)
            && (options.long
                || dense
                || options.intervals
                || options.together
                || options.cv
                || options.runaways))
    {
        return Err(USAGE.to_owned());
    }
    // These values have no effect on the other evaluations, so they stay
    // unknown names there.
    let used = |name: &String| match name.as_str() {
        "novel_lev" => dense,
        losses::LIST_MIN => options.losses || options.returns,
        "posture_low_m" | "posture_stand_m" => {
            dense || options.long || options.losses || options.returns
        }
        name => options.long || !LongSettings::has(name),
    };
    if !set_names.iter().all(used) || !options.long_settings.valid() {
        return Err(setting_error());
    }
    options.params.validate().map_err(|_| setting_error())?;
    for value in variants {
        let variant = parse_variant(&value, &options)?;
        if options.variants.iter().any(|v| v.name == variant.name) {
            return Err(VARIANT_ERROR.to_owned());
        }
        options.variants.push(variant);
    }
    if options.cv && (options.paths.len() < 3 || options.variants.len() < 2) {
        return Err("交差検証には3夜以上の記録と2つ以上の方式が必要です。".to_owned());
    }
    Ok(Some(options))
}

pub fn evaluate(options: &Options) -> Result<Report, crate::motion_record::ReadError> {
    replay::evaluate(options)
}

pub fn run(args: impl Iterator<Item = OsString>, out: &mut impl Write) -> Result<(), String> {
    run_with_diagnostics(args, out, &mut std::io::stderr().lock())
}

pub fn run_with_diagnostics(
    args: impl Iterator<Item = OsString>,
    out: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), String> {
    let Some(mut options) = parse_args(args)? else {
        return writeln!(
            out,
            "{USAGE}\n{HELP}\n{RUNAWAYS_HELP}\n{LONG_HELP}\n{LOSSES_HELP}\n{}\n{DENSE_HELP}\n{REFIT_HELP}",
            returns::HELP
        )
        .map_err(|_| WRITE_ERROR.to_owned());
    };
    refit::prepare(&mut options)?;
    run_options(&options, out, diagnostics)
}

pub(super) fn run_options(
    options: &Options,
    out: &mut impl Write,
    diagnostics: &mut impl Write,
) -> Result<(), String> {
    if options.runaways {
        let report = runaways::evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.json {
            runaways::report::write_json(&report, out)
        } else {
            runaways::report::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    if options.long {
        let report = long::evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.intervals {
            long::report::write_intervals(&report, out)
        } else if options.json {
            long::report::write_json(&report, out)
        } else {
            long::report::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    if options.returns {
        let report = returns::evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.json {
            returns::write_json(&report, out)
        } else {
            returns::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    if options.losses {
        let report = losses::evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.json {
            losses::report::write_json(&report, out)
        } else {
            losses::report::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    if let Some(dense) = &options.dense {
        let report = dense::evaluate(options, dense).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.intervals {
            dense::report::write_intervals(&report, out)
        } else if options.json {
            dense::report::write_json(&report, out)
        } else {
            dense::report::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    if options.comparison() {
        let report = comparison::evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
        if report.skipped.unjoined_segments != 0 {
            writeln!(
                diagnostics,
                "{}",
                crate::motion_record::ReadError::HeaderMismatch
            )
            .map_err(|_| WRITE_ERROR.to_owned())?;
        }
        return if options.intervals {
            comparison::write_intervals(&report, out)
        } else if options.json {
            comparison::write_json(&report, out)
        } else {
            comparison::write_text(&report, out)
        }
        .map_err(|_| WRITE_ERROR.to_owned());
    }
    let report = evaluate(options).map_err(|_| READ_ERROR.to_owned())?;
    if report.skipped.unjoined_segments != 0 {
        writeln!(
            diagnostics,
            "{}",
            crate::motion_record::ReadError::HeaderMismatch
        )
        .map_err(|_| WRITE_ERROR.to_owned())?;
    }
    if options.json {
        report::write_json(&report, out)
    } else {
        report::write_text(&report, out)
    }
    .map_err(|_| WRITE_ERROR.to_owned())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod runaway_arguments;
