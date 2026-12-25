# Terminal 3000

Lekki, szybki terminal dla Windows z kartami, podziałami, layoutami i alertami Claude Code.

> **Stan: M0 gotowe; M1 (jeden szybki panel) — bramka pomiarowa osiągnięta; M2 (karty i panele) w toku.** `t3k.exe` otwiera okno z jednym panelem PowerShella z klawiaturą, wklejaniem, zaznaczaniem, myszą i przewijaniem historii; nie ma jeszcze kart, podziałów ani ustawień. Nazwy "Terminal 3000" i `t3k.exe` są robocze.

## Po co

Własny terminal do wielu równoległych sesji Claude Code — natywnie w Windows i w WSL. Mieszanka pomysłów z MobaXterm i Terminatora, z jednym nadrzędnym celem: **ma być lekki i szybki**.

Planowane:

- cmd, Windows PowerShell, PowerShell 7 i wszystkie zainstalowane dystrybucje WSL,
- karty, a w każdej dowolne drzewo podziałów (wiersze, kolumny, siatka np. 2x3),
- nazwy i kolory kart oraz pojedynczych paneli,
- wszystko dostępne z menu, skrótem klawiszowym i z wiersza poleceń,
- layouty w JSON i sterowanie działającą instancją (`t3k new-tab`, `t3k split`, `t3k focus` ...),
- alerty, gdy Claude Code czeka na odpowiedź (przez hooki, bez czytania ekranu),
- przeciąganie plików na panel: kopiowanie do bieżącego katalogu albo wklejenie ścieżki.

Poza zakresem: przeglądarka SFTP, serwer X, menedżer sesji, wtyczki, Linux i macOS.

## Stos

Rust, natywna aplikacja Windows (bez Electrona i WebView), `alacritty_terminal` do stanu terminala i ConPTY, własne renderowanie GPU z atlasem glifów.

## Budowanie

Wymagania: Windows 10/11, `rustup` (wersję Rusta przypina `rust-toolchain.toml`), MSVC Build Tools.

```powershell
cargo build --release
.\target\release\t3k.exe --version
```

Testy i lint:

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Plan

| Kamień | Zakres | Stan |
|---|---|---|
| M1 | jeden szybki panel: ConPTY, renderowanie GPU, klawiatura, mysz, schowek | gotowe |
| M2 | karty, drzewo podziałów, nazwy i kolory, menu, konfigurowalne skróty | w toku |
| M3 | wiersz poleceń, layouty w JSON, lokalny drag and drop | — |
| M4 | alerty Claude Code | — |
| M5 | drag and drop przez sesję (WSL) | — |

## Licencja

[MIT](LICENSE).
