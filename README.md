# toast-haptic-notify

Windows에서 Claude Code 알림을 **토스트 알림**과 **Logitech MX Master 4 진동**으로 받는 Claude Code 플러그인.

| 상황 | 훅 | 진동 패턴 | 토스트 |
|---|---|---|---|
| 응답 완료 | `Stop` | `COMPLETED` | "작업 완료" |
| 권한 승인 대기 | `Notification` (`permission_prompt`) | `KNOCK` | "확인 필요" |
| 질문 창 | `PreToolUse` (`AskUserQuestion`) | `HAPPY_ALERT` | "질문" + 질문 내용 |

토스트는 15초 동안 떠 있다가 사라지고, 누르면 그 알림을 보낸 Claude Code로 이동한다. Windows Terminal이면 그 탭을 선택하고, VS Code 같은 다른 앱이면 그 창을 앞으로 가져온다.
그 탭(또는 창)을 이미 보고 있으면 토스트는 띄우지 않고 진동만 온다.

## 구성

- `.claude-plugin/plugin.json`: 플러그인 정보. `.claude-plugin/marketplace.json`: 이 저장소를 마켓플레이스로 쓰기 위한 목록.
- `hooks/hooks.json`: 플러그인 훅. 위 표의 세 상황과, 세션 시작 시 `claude-focus:` 주소 등록.
- `dist/toast-haptic-notify.exe`: 빌드한 실행 파일(약 380KB). 훅은 이 파일 하나만 실행한다. Windows 기본 DLL만 쓰므로 따로 설치할 것이 없다.
- `src/`: 실행 파일의 Rust 소스.
  - `main.rs`: 하위 명령, 토스트, 클릭 처리, 주소 등록, 로그.
  - `win.rs`: Claude Code가 떠 있는 곳 찾기(프로세스 트리, 콘솔 제목, 창), Windows Terminal 탭 찾기(UI Automation), 창 앞으로 가져오기.
  - `haptic.rs`: MX Master 4에 HID++ 2.0 명령으로 진동 파형을 재생한다(`SetupDi*`, `HidD_*`).

실행 파일의 하위 명령:

| 명령 | 하는 일 |
|---|---|
| `notify <Stop\|Notification\|Question> [--seconds 15]` | 훅 입력(stdin JSON)에서 작업 폴더 이름과 메시지를 읽어 토스트를 띄운다 |
| `haptic [파형 이름]` | 진동 파형을 재생한다. 기본 `COMPLETED` |
| `focus claude-focus:<PID>/<창 핸들>` | 토스트를 눌렀을 때 실행된다. Claude Code 탭이나 창을 앞으로 가져온다 |
| `register` | `claude-focus:` 주소를 현재 사용자(HKCU) 레지스트리에 등록한다. 실행 파일 경로가 바뀌었을 때만 다시 쓴다 |

콘솔 창이 깜빡이지 않도록 GUI 프로그램(`windows_subsystem = "windows"`)으로 빌드한다. 훅이 넘긴 stdin/stdout 파이프는 그대로 쓴다.

## 요구 사항

- Windows 10 이상 (Windows 11에서 확인)
- 탭 이동은 Windows Terminal, 창 이동은 VS Code 등 창이 있는 앱
- 진동: MX Master 4가 이 PC에 **Bluetooth로 직접** 연결되어 있을 것 (Logi Options+와 함께 써도 된다). MX Master 4가 없거나 진동 기능이 없는 마우스면 진동만 건너뛰고 토스트는 그대로 온다.

## 설치


```
/plugin marketplace add yeongkyo1997/toast-haptic-notify
/plugin install toast-haptic-notify@yeongkyo1997
```

또는 터미널에서 `claude plugin marketplace add yeongkyo1997/toast-haptic-notify` 뒤 `claude plugin install toast-haptic-notify@yeongkyo1997`. 설치 후 Claude Code를 다시 시작한다.

끄기: `/plugin`에서 비활성화하거나 `claude plugin disable toast-haptic-notify@yeongkyo1997`. 완전히 지울 때는 `claude plugin uninstall toast-haptic-notify@yeongkyo1997` 뒤 `reg delete HKCU\Software\Classes\claude-focus /f`.

진동 패턴을 바꾸려면 `hooks/hooks.json`의 `COMPLETED`, `KNOCK`, `HAPPY_ALERT`를 아래 파형 이름 중 하나로 바꾼다.

테스트:

```bash
dist/toast-haptic-notify.exe haptic COMPLETED
echo '{"cwd":"C:\\test"}' | dist/toast-haptic-notify.exe notify Stop --seconds 5
```

## 빌드

[Rust](https://rustup.rs/)가 필요하다. `x86_64-pc-windows-gnu`와 `x86_64-pc-windows-msvc` 둘 다 된다.

```bash
cargo build --release
cp target/release/toast-haptic-notify.exe dist/
```

실행 파일에는 오류 위치를 알리려고 소스 경로가 들어간다. 사용자 폴더 경로가 남지 않게 하려면 Git Bash에서 다음처럼 빌드한다.

```bash
W=$(cygpath -w "$HOME")
RUSTFLAGS="--remap-path-prefix=$W\\.cargo\\registry\\src=/cargo --remap-path-prefix=$(cygpath -w "$PWD")=/src" cargo build --release
```

GitHub Actions(`.github/workflows/build.yml`)가 push마다 빌드해서 실행 파일을 아티팩트로 올린다.

## 토스트 클릭으로 Claude Code를 찾는 방식

1. `notify`가 부모 프로세스를 거슬러 올라가 훅을 실행한 `claude.exe`의 PID를 찾는다.
2. `claude.exe`의 조상 프로세스로 어디서 실행 중인지 판단한다.
   - `WindowsTerminal.exe`가 있으면 **탭 모드**: 그 PID의 콘솔에 붙어(`AttachConsole`) 콘솔 제목을 읽는다. Windows Terminal에서는 이 제목이 탭 이름과 같다.
   - 기본 콘솔 창에서 실행 중이면 그 콘솔 창.
   - 그 밖(VS Code 등)에는 조상 프로세스 중 창을 가진 첫 프로세스의 창. 창이 여러 개면 작업 폴더 이름이 제목에 든 창을 고른다.
3. 지금 맨 앞 창이 그 창이면(탭 모드는 그 탭이 선택되어 있으면) 토스트를 띄우지 않는다.
4. 토스트의 `launch`를 `claude-focus:<PID>/<창 핸들>`로 둔다 (`activationType='protocol'`, 탭 모드는 창 핸들 0).
5. 토스트를 누르면 Windows가 등록된 주소 처리기로 `toast-haptic-notify.exe focus`를 실행한다. 창 핸들이 있으면 그 창을, 없으면 UI Automation으로 이름이 같은 Windows Terminal 탭을 찾아 선택하고 창을 앞으로 가져온다. 맨 앞의 상태 기호(`✳`, `◑` 등)는 바뀔 수 있어서, 정확히 일치하는 탭이 없으면 기호를 뺀 이름으로 다시 찾는다.

VS Code 안의 여러 터미널 중 특정 터미널까지 고르지는 못한다. 창만 앞으로 가져온다.

`focus`는 마지막 실행 결과(찾은 제목, 탭 목록, 성공 여부)를 `%TEMP%\claude-focus.log`에 한 줄로 덮어쓴다. `notify`는 토스트를 띄울지 판단한 근거(찾은 탭, 맨 앞 창, 선택된 탭)를 `%TEMP%\claude-notify.log`에 최근 30줄까지 남긴다.

참고: 토스트는 PowerShell의 앱 ID를 빌려 쓴다(따로 등록할 필요가 없다). 이 경우 토스트 객체의 `Activated` 이벤트가 전달되지 않아 주소 처리기 방식을 쓴다. Windows 기본 토스트는 5초쯤 뒤 들어가므로 `duration='long'`(약 25초)로 띄우고 15초가 지나면 `Hide()`로 거둔다. 이때 알림 센터에서도 지워진다. 이름이 같은 탭이 여럿이면 처음 찾은 탭으로 간다.

## 진동이 동작하는 방식

Logitech 공식 앱에는 외부 프로그램이 진동을 일으키는 방법이 없어서, [Solaar](https://pwr-solaar.github.io/Solaar/)가 쓰는 HID++ 명령을 직접 보낸다.

1. HID++ 채널(`usage_page 0xFF43`, `usage 0x0202`)을 연다. Bluetooth 직접 연결이라 device index는 `0xFF`.
2. Root feature(`0x0000`)의 getFeature로 햅틱 기능 `0x19B0`의 feature index를 찾는다.
3. 그 feature의 함수 `0x40`(play waveform)에 파형 번호 1바이트를 보낸다.

파형 이름: `SHARP_STATE_CHANGE` `DAMP_STATE_CHANGE` `SHARP_COLLISION` `DAMP_COLLISION` `SUBTLE_COLLISION` `HAPPY_ALERT` `ANGRY_ALERT` `COMPLETED` `SQUARE` `WAVE` `FIREWORK` `MAD` `KNOCK` `JINGLE` `RINGING` `WHISPER_COLLISION`

진동 세기는 Logi Options+의 햅틱 설정을 따른다. MX Master 4를 찾지 못하거나 진동 기능이 없으면 `haptic`은 `skipped: ...`를 출력하고 정상 종료(`exit 0`)한다. 그래서 Claude Code에 훅 오류가 표시되지 않고, 토스트는 별도 훅이라 그대로 온다.

## 참고

- [Solaar](https://github.com/pwr-Solaar/Solaar) — `HAPTIC = 0x19B0`, `HapticWaveForms`
- [mx4-haptic-linux](https://github.com/Physics-of-Data/mx4-haptic-linux)

## 라이선스

[MIT](LICENSE)
