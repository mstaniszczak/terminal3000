# Prototyp M2: okna, menu, hub, pierwszy plan

Mały program, który sprawdza pięć zachowań Windows, na których stoi projekt
kart, menu i wielu okien. Osobny pakiet cargo — nie należy do
workspace'u. Jedyna zależność: crate `windows` 0.101.0, jak w `crates/t3k`.

```powershell
cd spikes\m2-windows
cargo build --release
```

## Polecenia

| Polecenie | Pytanie | Fokus |
|---|---|---|
| `m2-windows idle --windows 1\|2 --devices 1\|2 --device hardware\|warp [--menu] [--ms 30000] [--client 640x400] [--out PLIK]` | 1 i 5: koszt bezczynnych okien | nie bierze |
| `m2-windows series [--rounds 3] [--ms 30000] [--out results/idle-series.jsonl]` | wszystkie konfiguracje naprzemiennie, z obserwacją zasłonięcia (ok. 14 min) | nie bierze |
| `m2-windows close --device hardware\|warp [--cycles 10] [--frames 144] [--out PLIK]` | 1: dwa łańcuchy w jednej pętli, zamykanie drugiego okna | nie bierze |
| `m2-windows menu-size [--out PLIK]` | 5: rozmiar obszaru klienta z paskiem menu | nie bierze |
| `m2-windows interactive [--out results/interactive.jsonl]` | 2, 3, 4 | **bierze — uruchamiać tylko ręcznie** |

Okna pomiarowe (`idle`, `series`, `close`) są „zawsze na wierzchu”, w prawym
dolnym rogu głównego monitora, pokazywane przez `SW_SHOWNOACTIVATE` z
`WS_EX_NOACTIVATE`; same się zamykają.

## Tryb interaktywny (ręcznie, ok. 5 minut)

```powershell
cd spikes\m2-windows
cargo run --release -- interactive
```

Otwierają się dwa okna: główne z instrukcją i paskiem menu oraz okno B. Nie
klikaj w konsolę w trakcie prób. Wszystkie klawisze wciśnięte w tych oknach
trafiają do pliku wyników — nie wpisuj nic prywatnego.

**Pytanie 2 — czy hub dostaje komunikaty w pętlach modalnych.** Drugi wątek
wysyła komunikaty do okna `HWND_MESSAGE` co ok. 10–16 ms, a hub ma timer 50 ms.
Wynik pojawia się po **wyjściu** z danego stanu (wiersze `"kind":"hub"`).

1. Przeciągaj ramkę okna przez 3 s, potem pasek tytułu przez 3 s.
2. Przytrzymaj pasek tytułu bez ruchu przez 3 s.
3. Kliknij pozycję paska menu, zostaw otwartą 3 s, Esc.
4. Kliknij prawym w oknie, zostaw menu kontekstowe 3 s, Esc.

Pola: `state` (`no_modal_loop` to punkt odniesienia, `nc_call`, `size_or_move`,
`menu_bar`, `popup_menu`), `posted` i `delivered` (wysłane i odebrane w czasie
stanu), `longest_message_gap_ms`, `max_latency_ms`, `timer_ticks`,
`longest_tick_gap_ms`. Różnica `posted`/`delivered` o 1 na granicy stanu jest
normalna.

**Pytanie 3 — Alt, F10 i menu.** Klawisze `1`–`4` wybierają wariant:

| Wariant | Co nie trafia do `DefWindowProc` |
|---|---|
| 1 | nic (tak działa Windows sam) |
| 2 | `WM_SYSCOMMAND(SC_KEYMENU)` po samym Alt lub F10 (dzisiejsze `t3k`) |
| 3 | `WM_(SYS)KEYDOWN/UP` dla Alt i F10 |
| 4 | jedno i drugie |

W wariantach 2–4 `WM_SYSCHAR` (poza spacją) też nie trafia do
`DefWindowProc`. W każdym wariancie:

1. Naciśnij i puść sam Alt — czy pasek się podświetla? (Esc wychodzi).
2. F10 (Esc).
3. Alt+F i Alt+X (w menu jest `&File`); Alt+Spacja (Esc).
4. Ctrl+Shift+F10, puść wszystko, odczekaj 2 s — czy menu zostało otwarte,
   czy działają strzałki i Enter? (Esc).
5. Puść sam AltGr; wpisz AltGr+A.

Zapisuje: każdy komunikat klawiatury (`"kind":"key"`, z polem
`to_def_window_proc` i stanem Ctrl/Shift/Alt), wejścia i wyjścia z pętli menu
(`"kind":"menu_loop"`), a po Ctrl+Shift+F10 wiersz `open_menu_result`
(`menu_loop_entered`, `returned_after_ms`). To, czy pasek widać podświetlony,
trzeba zanotować samemu.

**Pytanie 4 — `SetForegroundWindow` do okna B.** F5 (B normalne), F6 (B
zminimalizowane), F7 (B na innym monitorze), F8 (naciśnij i w ciągu 5 s kliknij
inny program), F9 (jak F8, B zminimalizowane). W oknie B Enter wraca do
głównego. Po F8/F9 popatrz na pasek zadań: czy przycisk miga. Zapisuje
(`"kind":"foreground"`): `we_were_foreground`, `returned`,
`target_is_foreground_after`, `flash_window_ex_returned`, a 500 ms później
`foreground_500ms_later`. W F8/F9 `we_were_foreground: true` oznacza, że
przełączenie na inny program nie nastąpiło i próbę trzeba powtórzyć.

Koniec: Ctrl+Shift+Q albo zamknięcie głównego okna (nie Esc — ten zamyka
menu). Ostatnie
wiersze to odcinki jeszcze otwarte i `summary`. Plik jest dopisywany
(`results/interactive.jsonl`).

**Ten tryb nie był uruchomiony przez autora prototypu** — sprawdzone są tylko
jego czyste części (liczenie odcinków, wybór komunikatów dla wariantów) w
`cargo test`.

## Wyniki

`results/*.jsonl` — surowe wiersze JSON z przebiegów automatycznych.
