use std::cell::{Cell, RefCell};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::sync::mpsc;

use openut_core::engine::Output;
use openut_core::rules::Step;
use openut_core::time::LogTime;

use crate::config::WatchConfig;
use crate::paths::TestDirectory;
use crate::source_fs::FsLogSource;
use crate::watcher::Watcher;

use super::super::message::tests::notice;
use super::*;

const HANDLE: u64 = 17;
const SHOW_FOR: Duration = Duration::from_secs(10);

#[test]
fn japanese_notice_raster_matches_the_lg3_baseline() {
    use sha2::{Digest, Sha256};

    // Captured from 41a470ae before the LG-3 extraction, using test_font().
    // Each record fixes the phrases, dimensions and SHA-256 of every RGBA byte.
    let expected = [
        r#"B1/0/None/0/false 1120 218 a410f0e367caa18e802fcc1d4571d08ccdc1c5cadde2a3b509db374043794b1f ["トラッカー2", "（…0001）", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/0/None/0/true 560 109 d941bc410d74d17507891309edf16ef02ce2c891d50e877766c7c5a0b370a261 ["トラッカー2", "（…0001）", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/0/None/1/false 1120 218 197deeb901345f89a3ea4f090f3cfff549a7719a9b1db34cb87bb455cb27cd68 ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/0/None/1/true 560 109 3257f796dba04ac30c3aa90d462e68de4041ebf371d454b2dee351e565ff0e5e ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/0/None/12/false 1120 218 08d4d39ddb8c1d75b1b8bd4bb2610c654bfd7b8939fd5562928fe2ba009a1388 ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/0/None/12/true 560 109 d8a8c472f085055cb2ec7fe04219b386090a7059133415ffdd1793118eaf8afc ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/0/false 1120 218 08d4d39ddb8c1d75b1b8bd4bb2610c654bfd7b8939fd5562928fe2ba009a1388 ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/0/true 560 109 d8a8c472f085055cb2ec7fe04219b386090a7059133415ffdd1793118eaf8afc ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/1/false 1120 284 a9180e35e3e7939135f38ec531f9e14470d3278c85a4ce89e1fff0c82dbad92a ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/1/true 560 142 5c3a56f8f269fcd15729d6ab0685d8a1475955b0937f0c603d817bc81ab4fd54 ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/12/false 1120 284 4f1fe4e0099ae575a1f2e1e964f3bc8958acf7d7a748ab4c5012ff775090646f ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/0/Some(19)/12/true 560 142 a77805fb6be4726f8e6c56aa23e26977168ce2c4a1a7ef4b451c6f9c7838902c ["トラッカー2", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/1/None/0/false 1120 218 7cb2c33e69f0eecf1cc6e87c4e1850de0a4320ca539c295033e4eec9faf63cbd ["トラッカー", "（…0001）", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/1/None/0/true 560 109 e376dc8fda741759a98300f9b2569254467f768ad35ce549b024bcf1ee7ef0fc ["トラッカー", "（…0001）", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/1/None/1/false 1120 218 5be24e123749c00cf2cd9419970a225cf3a1dc14d4c0534442dddb96a2388518 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/1/None/1/true 560 109 4f383a97adf25211d4f3c39b28b38f0bd8470dfe0c1ab18dcae755482dbc0f4a ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/1/None/12/false 1120 218 197deeb901345f89a3ea4f090f3cfff549a7719a9b1db34cb87bb455cb27cd68 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/1/None/12/true 560 109 3257f796dba04ac30c3aa90d462e68de4041ebf371d454b2dee351e565ff0e5e ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/0/false 1120 218 197deeb901345f89a3ea4f090f3cfff549a7719a9b1db34cb87bb455cb27cd68 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/0/true 560 109 3257f796dba04ac30c3aa90d462e68de4041ebf371d454b2dee351e565ff0e5e ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/1/false 1120 284 6fd59b0019c30cc64179740cb23db31d122d4d006be94d894e9ee85c173caa69 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/1/true 560 142 a52f6e3a4d9c06206734f3e1e3b1dfc5ef3cc943653bc94bfe628c2f6e66f8fb ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/12/false 1120 284 e0bb3bec97b7444a8aff1a8db986d5c98dcc8902fc28814ce2891503976406d9 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/1/Some(19)/12/true 560 142 7344b13126cc80f7edfb635e4ffcd97f5f221133047fcde6159704880f430291 ["トラッカー", "（…0001）", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/2/None/0/false 1120 218 05e1df0f965838826c1e503ef150ef3d483a8dc0a5c0f9e64b1dc060b07fddf3 ["★マークのトラッカー", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/2/None/0/true 560 109 750df179807fae325af800f0be6230732aa232e8194de72ae449f30d9b5b9f1b ["★マークのトラッカー", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/2/None/1/false 1120 218 e663263abe87415058cf0b6122cf84f682975d42d56f13cc49e6874842ff02f9 ["★マークのトラッカー", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/2/None/1/true 560 109 56c3f5d1d1a9ab9fdee6be9cbce9d0077f03f07e8a2109c16e3bda9dfdfbe469 ["★マークのトラッカー", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/2/None/12/false 1120 218 a146563cdbcfcd0fae5cdda17633e961c771157fe8ee259ed8f3f8bd85503030 ["★マークのトラッカー", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/2/None/12/true 560 109 61feb8d3784f0c4efcec165e8d2caa6f9b49898f03f5a33a0d40c1189b8400c8 ["★マークのトラッカー", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/0/false 1120 218 a146563cdbcfcd0fae5cdda17633e961c771157fe8ee259ed8f3f8bd85503030 ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/0/true 560 109 61feb8d3784f0c4efcec165e8d2caa6f9b49898f03f5a33a0d40c1189b8400c8 ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/1/false 1120 284 34d87d3a9809782edd9428bca4e2ac43018cc7a8e300dc353eab491ef1335319 ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/1/true 560 142 5b833b4ba52d47b252d3616219e5dd20d3a9ebed4b35217249c2671dd75bd267 ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/12/false 1120 284 33d3c7dfcaf9fde7f18c8a089654094ed13251dfa29bdb1fad34add7404f9dbd ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/2/Some(19)/12/true 560 142 9ce5504c9451b516b2277c66eaf2503d006d32cd1a9a5f25dbe57897b30e6d11 ["★マークのトラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/3/None/0/false 1120 218 75613bdb219e33ab4af102b696aa5a925aeaf91ce79eb8085c1c44c151562727 ["トラッカー", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/3/None/0/true 560 109 f9223aa57a1cd0ee1165e4606ded974a22e0510beb68c188f1c5315323a3ba03 ["トラッカー", "の電池が", "少なくなっています"] ["充電してください"]"#,
        r#"B1/3/None/1/false 1120 218 d83f4b4d8d904c53b677ed4940ad269e163a7746b62587dfa2ba78cbc1ae12d7 ["トラッカー", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/3/None/1/true 560 109 f709ae93f973374a19f533feffc84256563af366d1792c1217f16f798f410b8c ["トラッカー", "の電池が", "少なくなっています", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/3/None/12/false 1120 218 7cb2c33e69f0eecf1cc6e87c4e1850de0a4320ca539c295033e4eec9faf63cbd ["トラッカー", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/3/None/12/true 560 109 e376dc8fda741759a98300f9b2569254467f768ad35ce549b024bcf1ee7ef0fc ["トラッカー", "の電池が", "少なくなっています", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/0/false 1120 218 7cb2c33e69f0eecf1cc6e87c4e1850de0a4320ca539c295033e4eec9faf63cbd ["トラッカー", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/0/true 560 109 e376dc8fda741759a98300f9b2569254467f768ad35ce549b024bcf1ee7ef0fc ["トラッカー", "の電池が", "少なくなっています", "（残り19%）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/1/false 1120 218 5be24e123749c00cf2cd9419970a225cf3a1dc14d4c0534442dddb96a2388518 ["トラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/1/true 560 109 4f383a97adf25211d4f3c39b28b38f0bd8470dfe0c1ab18dcae755482dbc0f4a ["トラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか1件）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/12/false 1120 218 197deeb901345f89a3ea4f090f3cfff549a7719a9b1db34cb87bb455cb27cd68 ["トラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"B1/3/Some(19)/12/true 560 109 3257f796dba04ac30c3aa90d462e68de4041ebf371d454b2dee351e565ff0e5e ["トラッカー", "の電池が", "少なくなっています", "（残り19%）", "（ほか12件）"] ["充電してください"]"#,
        r#"N2/0/None/0/false 1120 218 490cdc7343e0d9583e9ddacd9aea574f40a9edd09b5cac3712d04b2540ad8d01 ["トラッカー2", "（…0001）", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/0/None/0/true 560 109 37b873c4735d34ecafeb5c96e79e74f5f20178894e9e3dfb164003b45bebd5a4 ["トラッカー2", "（…0001）", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/0/None/1/false 1120 218 ff72629fe6530b59b1f383c4cad802019331fa8af518ee132c43ca38aa8de4ac ["トラッカー2", "（…0001）", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/0/None/1/true 560 109 5bc637869be83970784b69f4a1db1ec93108928f410de05a174d7c42a0cd9209 ["トラッカー2", "（…0001）", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/0/None/12/false 1120 218 58e7c421957ef61d2e9fecdd3b17a25ec9d3f0c5392b95adea90155db2ec5e77 ["トラッカー2", "（…0001）", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/0/None/12/true 560 109 8fb91a44a5ededce5f2e7719335d5fba166ed116e6d88b7de2e1acc375f43e13 ["トラッカー2", "（…0001）", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/0/false 1120 218 9e88df9fc8703a1dea71580aac463ea19a2d8608c5149862b4d419b77b91e5fc ["トラッカー", "（…0001）", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/0/true 560 109 54fcf2aa04f4043e6bf449834e2c2b6308705efb0aaff40442f4ad53c7bf31e9 ["トラッカー", "（…0001）", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/1/false 1120 218 9b11e7ccd0ab5ff700c6526c22c307276a043db4107f4d8e8b9a72601ddc38cc ["トラッカー", "（…0001）", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/1/true 560 109 d8db1a686cdf03e5b8fcc4568b073e8a6315842187e22edcac3b900c83c61aa3 ["トラッカー", "（…0001）", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/12/false 1120 218 ff72629fe6530b59b1f383c4cad802019331fa8af518ee132c43ca38aa8de4ac ["トラッカー", "（…0001）", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/1/None/12/true 560 109 5bc637869be83970784b69f4a1db1ec93108928f410de05a174d7c42a0cd9209 ["トラッカー", "（…0001）", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/0/false 1120 218 344812c43d54e6b88b72ae44e77e7471b1ce1ef75c24c00fdeac792a1f72230c ["★マークのトラッカー", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/0/true 560 109 1c6e8278ebff51a277e58aba8330d50728edf752483eec859d338571aa2ec445 ["★マークのトラッカー", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/1/false 1120 218 49cb3ad0ac4a857455e808b8d0641ddc6254dfba6aac6df785c4d08af020516d ["★マークのトラッカー", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/1/true 560 109 9bc7216546631a12ec63ef39dbfa3d1f789cff2a4b8af8481c5fb9d31751121c ["★マークのトラッカー", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/12/false 1120 218 e3d2c7fd0cdd5c7f97f3138500d114e6d1979105997ea6f3ce3a374ba50295c0 ["★マークのトラッカー", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/2/None/12/true 560 109 9d9dad9ff02c36b4c320721bad6a913c575928572bf5a51e6d231c4fe7edbbbc ["★マークのトラッカー", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/0/false 1120 218 effb721a9c619a08413cd8ad0b815ab290a9897da6a76601764e855ae305f029 ["トラッカー", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/0/true 560 109 8571928e8bf7ef46c7ddc1beeaf11521559d5aa3ecf0a8c05bd713f88ececb5b ["トラッカー", "の接続が", "切れました"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/1/false 1120 218 20a36abadac7532881199788b3abe2e01d2a6f9eebea68e6344985bf26bd1842 ["トラッカー", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/1/true 560 109 03c4757c8fdaa9f43548729ce8157f07cc60270592579cbb8ce070706e0f216a ["トラッカー", "の接続が", "切れました", "（ほか1件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/12/false 1120 218 9e88df9fc8703a1dea71580aac463ea19a2d8608c5149862b4d419b77b91e5fc ["トラッカー", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
        r#"N2/3/None/12/true 560 109 54fcf2aa04f4043e6bf449834e2c2b6308705efb0aaff40442f4ad53c7bf31e9 ["トラッカー", "の接続が", "切れました", "（ほか12件）"] ["電源ボタンを押して、", "電源を入れてください"]"#,
    ];
    let mut case = 0;
    let font = pixels::test_font();
    for rule in [RuleId::B1, RuleId::N2] {
        for label in 0..4 {
            for percent in [None, Some(19)] {
                if rule == RuleId::N2 && percent.is_some() {
                    continue;
                }
                for count in [0, 1, 12] {
                    let mut notice = notice(rule);
                    notice.channel = Some(Channel::Vr);
                    notice.battery_percent = percent;
                    notice.other_count = count;
                    match label {
                        1 => notice.target.hub_number = None,
                        2 => {
                            notice.target.serial_tail = None;
                            notice.target.host = true;
                        }
                        3 => notice.target.serial_tail = None,
                        _ => {}
                    }
                    let text = VrText::from_notice(&notice).unwrap();
                    let (headline, action) = text.phrases(Language::Ja);
                    for half in [false, true] {
                        let headline_refs: Vec<_> = headline.iter().map(String::as_str).collect();
                        let action_refs: Vec<_> = action.iter().map(String::as_str).collect();
                        let image = pixels::render_notice(
                            Some(&font),
                            &headline_refs,
                            &action_refs,
                            text.mark(),
                            half,
                        )
                        .unwrap();
                        let hash: String = Sha256::digest(&image.rgba)
                            .iter()
                            .map(|byte| format!("{byte:02x}"))
                            .collect();
                        let record = format!(
                            "{rule:?}/{label}/{percent:?}/{count}/{half} {} {} {hash} {headline:?} {action:?}",
                            image.width, image.height
                        );
                        assert_eq!(record, expected[case]);
                        case += 1;
                    }
                }
            }
        }
    }
    assert_eq!(case, expected.len());
}

#[derive(Default)]
struct FakeClient {
    state: Cell<ClientState>,
    commands: RefCell<Vec<OverlayCommand>>,
    refuse_next: Cell<bool>,
    reject_full_image: Cell<bool>,
    reject_layer: Cell<bool>,
}

impl FakeClient {
    fn connect(&self, epoch: u64) {
        self.state.set(ClientState {
            connected: true,
            connection_epoch: epoch,
            ..ClientState::default()
        });
    }

    fn take_commands(&self) -> Vec<OverlayCommand> {
        self.commands.take()
    }
}

impl OverlayClient for FakeClient {
    fn state(&self) -> ClientState {
        self.state.get()
    }

    fn submit(
        &self,
        epoch: u64,
        command: OverlayCommand,
    ) -> Result<Receiver<OverlayResult>, OverlayCommand> {
        assert!(self.state().connected);
        assert_eq!(epoch, self.state().connection_epoch);
        if self.refuse_next.replace(false) {
            return Err(command);
        }
        let reply = match &command {
            OverlayCommand::CreateNotice { .. } => Ok(Some(CreatedOverlay::Notice {
                handle: HANDLE,
                layer_error: self.reject_layer.get().then(|| "order rejected".into()),
            })),
            OverlayCommand::SetImage { width: 2, .. } if self.reject_full_image.get() => {
                Err("full image rejected".into())
            }
            _ => Ok(None),
        };
        self.commands.borrow_mut().push(command);
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(reply).unwrap();
        Ok(rx)
    }
}

fn battery(percent: u8) -> Notice {
    Notice {
        channel: Some(Channel::Vr),
        battery_percent: Some(percent),
        ..notice(RuleId::B1)
    }
}

fn standby() -> Notice {
    Notice {
        channel: Some(Channel::Vr),
        ..notice(RuleId::N2)
    }
}

/// Stands for the battery percentage in the drawn image of a standby notice.
const STANDBY: u8 = 200;

fn draw(image: &NoticeImage) -> io::Result<pixels::Image> {
    let width = if image.half_size { 1 } else { 2 };
    let percent = match image.text.mark() {
        pixels::Mark::Battery(percent) => percent.unwrap(),
        pixels::Mark::Power => STANDBY,
    };
    Ok(pixels::Image {
        width,
        height: 1,
        rgba: vec![percent; width as usize * 4],
    })
}

fn image(width: u32, percent: u8) -> OverlayCommand {
    OverlayCommand::SetImage {
        handle: HANDLE,
        width,
        height: 1,
        rgba: vec![percent; width as usize * 4],
    }
}

fn tick(overlay: &mut NoticeOverlay, client: &FakeClient, now: Instant) {
    overlay.update(client, now, draw).unwrap();
}

fn show(overlay: &mut NoticeOverlay, client: &FakeClient, now: Instant) {
    for _ in 0..4 {
        tick(overlay, client, now);
    }
}

#[test]
fn replaces_a_notice_and_hides_ten_seconds_after_the_replacement() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();

    overlay.push(&battery(19));
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [
            OverlayCommand::CreateNotice {
                key: "openut.battery".into(),
                name: "OpenUT".into(),
                width_m: 0.56,
                transform: HMD_TRANSFORM,
                sort_order: u32::MAX,
                visible_in_dashboard: true,
            },
            image(2, 19),
            OverlayCommand::Show { handle: HANDLE },
        ]
    );

    let next = now + Duration::from_secs(3);
    overlay.push(&battery(14));
    show(&mut overlay, &client, next);
    assert_eq!(
        client.take_commands(),
        [image(2, 14), OverlayCommand::Show { handle: HANDLE }]
    );
    let deadline = next + SHOW_FOR;
    tick(&mut overlay, &client, deadline - Duration::from_millis(1));
    assert!(client.take_commands().is_empty());
    tick(&mut overlay, &client, deadline);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
    tick(&mut overlay, &client, deadline + SHOW_FOR);
    assert!(client.take_commands().is_empty());

    overlay.shutdown(&client);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Destroy { handle: HANDLE }]
    );
}

#[test]
fn displays_both_battery_notices_from_one_log_poll_in_order() {
    let scratch = TestDirectory::new().unwrap();
    let server = scratch.0.join("ViveTrackerServer_20261128.txt");
    let source = FsLogSource::new(&scratch.0);
    let config = WatchConfig {
        poll_ms: 20_000,
        lateness_ms: 0,
        ..WatchConfig::default()
    };
    let poll_ms = i64::try_from(config.poll_ms).unwrap();
    let mut watcher = Watcher::new(config);
    watcher.set_steamvr_running(true);

    let time = |ms| LogTime(1_795_824_000_000 + ms);
    let row = |ms, body: &str| format!("[{} +0 0x1 INFO Test] [1] {body}\n", time(ms));
    let battery_row = |ms, tracker, percent| {
        row(
            ms,
            &format!(
                "display index: {tracker}, device index: {tracker}, connected: 1, charging: 0, percentage: {percent}, map status: 6, map state: 2, is host: 0, bIsConnectedOnUSB: 0"
            ),
        )
    };
    let baseline = row(0, "Tracker Server Starts.")
        + &row(1_000, "Add new tracker: (2), connection type: 1")
        + &row(1_200, "Add new tracker: (3), connection type: 1")
        + &battery_row(1_500, 2, 25)
        + &battery_row(1_600, 3, 25);
    fs::write(&server, baseline).unwrap();
    assert!(!watcher.poll(&source, time(2_000), None).catching_up);
    let appended = battery_row(3_000, 2, 19) + &battery_row(15_000, 3, 18);
    OpenOptions::new()
        .append(true)
        .open(&server)
        .unwrap()
        .write_all(appended.as_bytes())
        .unwrap();

    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let batch = watcher.poll(&source, time(2_000 + poll_ms), None);
    let mut pushes = Vec::new();
    for result in batch.outputs {
        if let Output::Notice(notice) = result
            && notice.push
        {
            pushes.push((
                notice.rule,
                notice.channel,
                notice.battery_percent,
                notice.other_count,
            ));
            overlay.push(&notice);
        }
    }
    assert_eq!(
        pushes,
        [
            (RuleId::B1, Some(Channel::Vr), Some(19), 0),
            (RuleId::B1, Some(Channel::Vr), Some(18), 0),
        ]
    );

    let now = Instant::now();
    show(&mut overlay, &client, now);
    let first = client.take_commands();
    assert!(matches!(&first[0], OverlayCommand::CreateNotice { .. }));
    assert_eq!(
        first[1..],
        [image(2, 19), OverlayCommand::Show { handle: HANDLE }]
    );
    tick(
        &mut overlay,
        &client,
        now + SHOW_FOR - Duration::from_millis(1),
    );
    assert!(client.take_commands().is_empty());

    show(&mut overlay, &client, now + SHOW_FOR);
    assert_eq!(
        client.take_commands(),
        [image(2, 18), OverlayCommand::Show { handle: HANDLE }]
    );
    tick(
        &mut overlay,
        &client,
        now + SHOW_FOR * 2 - Duration::from_millis(1),
    );
    assert!(client.take_commands().is_empty());
    tick(&mut overlay, &client, now + SHOW_FOR * 2);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
}

#[test]
fn only_vr_pushes_are_drawn_and_old_connection_work_is_cleared() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    let now = Instant::now();

    overlay.push(&battery(19));
    overlay.push(&battery(17));
    tick(&mut overlay, &client, now);
    client.connect(1);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    for unrelated in [
        notice(RuleId::B1),
        Notice {
            push: false,
            ..battery(19)
        },
        Notice {
            step: Step::Resolved,
            ..battery(19)
        },
        Notice {
            rule: RuleId::R4,
            ..battery(19)
        },
        Notice {
            rule: RuleId::R5,
            ..battery(19)
        },
        notice(RuleId::N2),
        Notice {
            push: false,
            ..standby()
        },
    ] {
        overlay.push(&unrelated);
        tick(&mut overlay, &client, now);
    }
    assert!(client.take_commands().is_empty());

    overlay.push(&battery(19));
    overlay.push(&battery(16));
    tick(&mut overlay, &client, now);
    assert!(matches!(
        client.take_commands().as_slice(),
        [OverlayCommand::CreateNotice { .. }]
    ));
    client.connect(2);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    overlay.push(&battery(18));
    show(&mut overlay, &client, now);
    client.take_commands();
    client.state.set(ClientState::default());
    overlay.shutdown(&client);
    tick(&mut overlay, &client, now + SHOW_FOR);
    assert!(client.take_commands().is_empty());
}

#[test]
fn failed_overlay_upload_is_retried_once_at_half_size() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    client.reject_full_image.set(true);
    let now = Instant::now();

    overlay.push(&battery(19));
    overlay.push(&battery(18));
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands()[1..],
        [
            image(2, 19),
            image(1, 19),
            OverlayCommand::Show { handle: HANDLE }
        ]
    );

    overlay.image_failed(1, HANDLE);
    assert!(overlay.update(&client, now, draw).is_err());
    tick(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [OverlayCommand::Hide { handle: HANDLE }]
    );
    client.reject_full_image.set(false);
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [image(2, 18), OverlayCommand::Show { handle: HANDLE }]
    );
}

#[test]
fn asynchronous_image_failure_is_scoped_to_the_live_notice_overlay() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(4);
    let now = Instant::now();
    overlay.push(&battery(19));
    show(&mut overlay, &client, now);
    client.take_commands();

    overlay.image_failed(3, HANDLE);
    overlay.image_failed(4, HANDLE + 1);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());

    overlay.image_failed(4, HANDLE);
    show(&mut overlay, &client, now);
    assert_eq!(
        client.take_commands(),
        [image(1, 19), OverlayCommand::Show { handle: HANDLE }]
    );
}

#[test]
fn a_full_worker_queue_does_not_force_another_render() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(19));
    tick(&mut overlay, &client, now);
    client.take_commands();

    client.refuse_next.set(true);
    tick(&mut overlay, &client, now);
    assert!(client.take_commands().is_empty());
    overlay
        .update(&client, now, |_| panic!("rendered twice"))
        .unwrap();
    assert_eq!(client.take_commands(), [image(2, 19)]);
}

#[test]
fn overlay_copy_keeps_battery_percentage_and_grouped_count_intact() {
    let mut notice = battery(19);
    notice.other_count = 4;
    let text = VrText::from_notice(&notice).unwrap();
    let (headline, action) = text.phrases(Language::Ja);
    assert_eq!(
        headline,
        [
            "トラッカー2",
            "（…0001）",
            "の電池が",
            "少なくなっています",
            "（残り19%）",
            "（ほか4件）"
        ]
    );
    assert_eq!(action, ["充電してください"]);
}

#[test]
fn standby_copy_keeps_its_phrases_and_has_every_glyph() {
    let mut notice = standby();
    notice.other_count = 2;
    let text = VrText::from_notice(&notice).unwrap();
    let (headline, action) = text.phrases(Language::Ja);
    assert_eq!(
        headline,
        [
            "トラッカー2",
            "（…0001）",
            "の接続が",
            "切れました",
            "（ほか2件）"
        ]
    );
    assert_eq!(action, ["電源ボタンを押して、", "電源を入れてください"]);
    assert_eq!(text.mark(), pixels::Mark::Power);
    notice.target.serial_tail = None;
    for host in [false, true] {
        notice.target.host = host;
        for notice in [&notice, &battery(100)] {
            let text = VrText::from_notice(notice).unwrap();
            let (headline, action) = text.phrases(Language::Ja);
            for character in headline.iter().chain(&action).flat_map(|line| line.chars()) {
                assert!(pixels::REQUIRED.contains(character), "{character}");
            }
        }
    }
}

#[test]
fn a_notice_of_another_kind_waits_until_the_visible_one_expires() {
    let kinds = [(battery(19), 19), (standby(), STANDBY)];
    for ((first, first_image), (second, second_image)) in [
        (kinds[0].clone(), kinds[1].clone()),
        (kinds[1].clone(), kinds[0].clone()),
    ] {
        let mut overlay = NoticeOverlay::new(SHOW_FOR);
        let client = FakeClient::default();
        client.connect(1);
        let now = Instant::now();
        overlay.push(&first);
        show(&mut overlay, &client, now);
        assert_eq!(client.take_commands()[1], image(2, first_image));

        overlay.push(&second);
        let deadline = now + SHOW_FOR;
        for at in [now, now + SHOW_FOR / 2, deadline - Duration::from_millis(1)] {
            show(&mut overlay, &client, at);
            assert!(client.take_commands().is_empty());
        }
        show(&mut overlay, &client, deadline);
        assert_eq!(
            client.take_commands(),
            [
                image(2, second_image),
                OverlayCommand::Show { handle: HANDLE }
            ]
        );
        tick(
            &mut overlay,
            &client,
            deadline + SHOW_FOR - Duration::from_millis(1),
        );
        assert!(client.take_commands().is_empty());
        tick(&mut overlay, &client, deadline + SHOW_FOR);
        assert_eq!(
            client.take_commands(),
            [OverlayCommand::Hide { handle: HANDLE }]
        );
    }
}

#[test]
fn a_waiting_standby_is_shown_before_a_waiting_battery_notice() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.connect(1);
    let now = Instant::now();
    overlay.push(&battery(19));
    overlay.push(&standby());
    overlay.push(&battery(18));
    let mut shown = Vec::new();
    for step in 0..3 {
        show(&mut overlay, &client, now + SHOW_FOR * step);
        shown.extend(
            client
                .take_commands()
                .into_iter()
                .filter(|command| matches!(command, OverlayCommand::SetImage { .. })),
        );
        assert_eq!(shown.len(), step as usize + 1);
    }
    assert_eq!(shown, [image(2, STANDBY), image(2, 19), image(2, 18)]);
}

#[test]
fn a_rejected_layer_setting_is_reported_once_and_the_notice_still_shows() {
    let mut overlay = NoticeOverlay::new(SHOW_FOR);
    let client = FakeClient::default();
    client.reject_layer.set(true);
    let now = Instant::now();
    let mut warnings = Vec::new();
    for epoch in [1, 2] {
        client.connect(epoch);
        tick(&mut overlay, &client, now);
        overlay.push(&standby());
        for _ in 0..4 {
            tick(&mut overlay, &client, now);
            warnings.extend(overlay.take_layer_warning());
        }
        assert_eq!(
            client.take_commands()[1..],
            [image(2, STANDBY), OverlayCommand::Show { handle: HANDLE }]
        );
    }
    assert_eq!(
        warnings,
        ["VR 内の通知をほかの画面より手前に表示する設定ができませんでした（order rejected）。"]
    );
}
