<!-- source: README.md sha256:49bbda21a39c -->

[日本語](../../../README.md) | [English](../en/README.md) | 한국어

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../../design/ui/brand/openut-logo-on-dark.svg">
    <img src="../../design/ui/brand/openut-logo-on-light.svg" alt="OpenUT" width="400">
  </picture>
</p>

<p align="center">VIVE Hub 대신 Windows의 SteamVR에서 VIVE 얼티미트 트래커를 사용하기 위한 비공식 소프트웨어</p>

<p align="center">
  <a href="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml"><img src="https://github.com/Rytaryu/OpenUT/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="../../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows-0078D4.svg" alt="Platform: Windows">
  <img src="https://img.shields.io/badge/status-in%20development-orange.svg" alt="Status: in development">
</p>

<p align="center">OpenUT는 비공식 소프트웨어입니다. HTC, VIVE, Valve와 관련이 없으며 승인이나 지원도 받지 않았습니다.</p>

## OpenUT란

OpenUT는 VIVE Hub 대신 Windows의 SteamVR에서 VIVE 얼티미트 트래커를 사용하기 위한 PC 측 소프트웨어입니다(Rust로 개발).

- **일상적인 사용을 PC 측에서 담당**: VIVE Hub를 시작하지 않고도 OpenUT에서 트래킹 시작, SteamVR로 전달, 공간 보정, 페어링, 방 지도 생성(트래커 설정)을 할 수 있습니다.
- **문제 예방 및 안내**: VIVE Hub에서 자주 발생하는 "일부 트래커에서 트래킹이 시작되지 않는" 오류를 피하는 구조를 넣었습니다. 그래도 트래킹이 시작되지 않을 때는 메인 창에 대처 방법을 표시합니다.
- **트래킹이 끊겨도 위치를 계속 전달**: 카메라 트래킹을 잃은 트래커의 위치를 헤드셋과 다른 트래커의 움직임으로부터 추정합니다. 다음 버전(0.2.0)에 들어갈 시험 기능입니다.
- **VIVE Hub와의 병행 사용 지원**: VIVE Hub의 로그를 감시해 트래킹이 시작되지 않거나 끊기는 이유와 대처 방법을 안내하는 기능도 갖추고 있습니다.

## 현재 할 수 있는 것

현재 **클로즈 베타**입니다. 최신 공개 버전은 0.1.6이며, 개발자는 VIVE Hub를 사용하지 않고 OpenUT만으로 매일 풀트래킹을 하고 있습니다.

| 기능 | 상태 | 비고 |
|---|---|---|
| VIVE Hub 없는 트래킹 | 사용 가능 | 동글 연결, 트래킹 시작, SteamVR로 전달 |
| 공간 보정 | 사용 가능 | VR 안에서 트래커와 컨트롤러를 함께 쥐고 8자를 그립니다 |
| 페어링 및 트래커 설정 | 사용 가능 | 페어링 해제는 아직 실기 확인이 끝나지 않았습니다 |
| 앱 내 업데이트 | 사용 가능 | 설정의 "정보"에서 업데이트할 수 있습니다 |
| 문제 신고용 파일 생성 | 사용 가능 | 자동 전송하지 않습니다. 익명 처리한 파일을 문제 신고에 첨부할 수 있습니다 |
| VIVE Hub 로그 감시 및 안내 | 사용 가능 | VIVE Hub와 함께 사용할 때의 이상 감지, 안내, 알림, 일별 집계 |
| 트래킹 끊김 중 위치 추정 | 다음 버전(0.2.0) | 시험 기능입니다. 설정에서 끌 수 있습니다 |
| 펌웨어 업데이트 | 사용 불가 | 계속 VIVE Hub를 사용합니다 |

알려진 제약은 [알려진 제약과 확인된 조합(일본어)](../known-issues.md)에 정리되어 있습니다.

OpenUT가 트래커와 동글에 보내는 명령은 설계 목록([docs/design/commands.md](../../design/commands.md))에 실린 것뿐입니다. 펌웨어 쓰기나 공장 초기화 등 기기를 손상할 우려가 있는 명령은 보내지 않습니다.

## 필요한 것

- **OS**: Windows
- **VR 환경**: SteamVR
- **기기**: VIVE 얼티미트 트래커, VIVE 무선 동글

OpenUT는 트래커의 펌웨어를 덮어쓰거나 트래커 내부 처리를 바꾸지 않습니다. 펌웨어와 드라이버 업데이트에는 계속 **VIVE Hub**를 사용합니다.

## 시작하기

현재 클로즈 베타 버전을 배포하고 있습니다. 일반 공개 안내는 아직 하지 않았습니다. 일반 공개(1.0.0)를 목표로 준비하고 있습니다.

클로즈 베타 버전을 받으신 분은 아래 가이드를 확인하세요. 아래 가이드 링크는 영어 페이지로 연결됩니다(알려진 제약 페이지는 일본어입니다).

- [시작하기(설치, 첫 실행, VIVE Hub로 되돌리는 절차)](../en/getting-started.md)
- [매일 사용하는 방법](../en/daily-use.md)
- [페어링](../en/pairing.md)
- [트래커 설정(트래킹 맵 생성)](../en/setup.md)
- [업데이트와 제거](../en/update-and-uninstall.md)
- [SteamVR 드라이버를 수동으로 고치기](../en/steamvr-driver.md)
- [문제가 생겼을 때](../en/troubleshooting.md)
- [알려진 제약과 확인된 조합(일본어)](../known-issues.md)

## 앞으로의 계획

| 단계 | 만드는 것 | 상태 |
|---|---|---|
| 기반 | 검사, 로그 익명화, 재생 테스트, VIVE Hub 로그 읽기 | 완료 |
| 로그 감시(VIVE Hub와 병행) | 이상 감지 및 안내, 일별 집계, 알림, 트레이와 메인 창 | 완료 |
| VIVE Hub 없는 기본 기능 | 동글 연결, 트래킹, SteamVR 연동, 공간 보정, 페어링, 트래커 설정 | 완료(0.1.0으로 공개. 2026년 12월 8일) |
| 품질 개선(0.1.x) | 사용 중 발견된 과제 수정, 보정 개선 | 0.1.6 공개(2026년 12월 17일) |
| 0.2.0 | 트래킹 끊김 중 위치 추정 | 개발 버전에서 확인 중 |
| 1.0.0(일반 공개) | 안정 버전과 베타를 나눈 배포, 영어, 중국어, 한국어 지원 | 준비 중 |

## 개발에 관심이 있는 분께

이 프로젝트는 여러 AI 에이전트가 역할을 나누어 개발하고 있습니다. Issue와 PR은 그 인수인계에 사용하고 있습니다. 외부의 Issue와 PR은 환영하지만, 반영 여부는 이쪽에서 결정합니다.

### 빌드와 검사

Rust로 개발하고 있습니다(툴체인은 `rust-toolchain.toml`에서 지정). PR을 내기 전에 다음 검사를 실행하세요.

```bash
bash .github/scripts/verify.sh
```

### 주요 문서

- [AGENTS.md](../../../AGENTS.md) — 개발에 참여하는 모든 에이전트와 개발자를 위한 공통 규칙
- [docs/project/STATUS.md](../../project/STATUS.md) — 현재 상황과 다음 작업
- [docs/product/PRD.md](../../product/PRD.md) — 요구사항(PRD)
- [docs/design/overview.md](../../design/overview.md) — 설계 개요
- [docs/project/OPERATING.md](../../project/OPERATING.md) — 개발 체제, 진행 방식, PR 및 리뷰 규칙

### 로그를 올릴 때 주의사항

Issue나 PR에 로그를 올릴 때는 **일련 번호, 무선 주소, Wi-Fi 이름과 비밀번호, PC 이름, 사용자 폴더 이름**을 다른 값으로 바꾸어 지우고, 올리기 전에 내용을 직접 확인하세요. 트래커 내부 로그에는 신체 움직임(위치와 방향) 기록이 들어가므로, 공개해도 괜찮은지 올리는 본인이 판단하세요.

## 주의사항과 라이선스

- 동글이나 트래커에 명령을 보내는 소프트웨어는 기기를 손상할 우려가 있습니다. 이 저장소의 코드는 **무보증**입니다.
- HTC 바이너리나 펌웨어, 라이선스 표시가 없는 타인의 코드, 익명화하지 않은 사용자 로그는 저장소에 넣지 않습니다.
- 라이선스: MIT License([LICENSE](../../../LICENSE))
- `.claude/skills/`에 있는 것은 개발을 담당하는 AI가 사용하는 스킬로, OpenUT의 일부가 아닙니다. 각각의 배포원 라이선스를 따릅니다([.claude/skills/README.md](../../../.claude/skills/README.md)).
- 이 번역은 AI가 만들었습니다. 수정을 요청하려면 [Issue를 등록하세요](https://github.com/Rytaryu/OpenUT/issues/new).
