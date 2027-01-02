use std::ffi::OsString;

use openut::motion_eval::{Options, parse_args};

fn parse(args: &[&str]) -> Result<Options, String> {
    parse_args(
        std::iter::once(OsString::from("synthetic.jsonl")).chain(args.iter().map(OsString::from)),
    )
    .map(|opts| opts.unwrap())
}

#[test]
fn hold_mixture_accepts_either_order_and_requires_both_prerequisites() {
    assert_eq!(parse(&[]).unwrap().params.mix_hold, 1.0);
    for values in [
        ["mix_hold=0", "mix_joint=1", "ood_mix=2"],
        ["ood_mix=2", "mix_joint=1", "mix_hold=0"],
    ] {
        let options = parse(&["--set", values[0], "--set", values[1], "--set", values[2]])
            .expect("global settings after all options are read");
        assert_eq!(options.params.mix_hold, 0.0);
        assert_eq!(options.params.mix_joint, 1.0);
        assert_eq!(options.params.ood_mix, 2.0);

        let variant = format!("candidate=ridge,gate=turn,{}", values.join(","));
        let parsed = parse(&["--variant", &variant]).unwrap();
        assert_eq!(parsed.variants[0].params.mix_hold, 0.0);
        assert_eq!(parsed.params.mix_hold, 1.0);
    }

    for values in [
        ["mix_hold=0", "mix_joint=0", "ood_mix=2"],
        ["ood_mix=2", "mix_joint=0", "mix_hold=0"],
        ["mix_hold=0", "mix_joint=1", "ood_mix=1"],
        ["ood_mix=1", "mix_joint=1", "mix_hold=0"],
        ["mix_hold=2", "mix_joint=1", "ood_mix=2"],
    ] {
        assert!(parse(&["--set", values[0], "--set", values[1], "--set", values[2]]).is_err());
        let variant = format!("candidate=ridge,gate=turn,{}", values.join(","));
        assert!(parse(&["--variant", &variant]).is_err());
    }
}

#[test]
fn legs_and_estimated_torso_do_not_require_mixing_with_the_held_position() {
    for mode in ["0", "1"] {
        let variant = format!("candidate=ridge,gate=turn,leg=1,torso_est=1,ood_mix={mode}");
        let options = parse(&["--variant", &variant, "--set", "fit_watch=1"]).unwrap();
        let params = &options.variants[0].params;
        assert_eq!(params.leg, 1.0);
        assert_eq!(params.torso_est, 1.0);
        assert_eq!(params.fit_watch, 1.0);
        assert_eq!(params.mix_hold, 1.0);
        assert!(
            parse(&["--variant", &variant]).is_err(),
            "fit_watch is still required for legs"
        );

        let torso_only = format!("candidate=ridge,gate=turn,torso_est=1,ood_mix={mode}");
        assert_eq!(
            parse(&["--variant", &torso_only]).unwrap().variants[0]
                .params
                .torso_est,
            1.0
        );
    }
}
