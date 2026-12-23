# Debugger pracuje w procesie, którego klient nie zabija

Status: przyjęte 24.12.2026.

Klient oparty na Node, na przykład VS Code, umieszcza uruchamiane procesy w obiekcie Job. Gdy klient nagle zniknie, Windows zabija wszystko w tym Jobie. Debugger ginął, zanim zauważył koniec wejścia, a z nim podłączony program.

Dlatego proces uruchomiony przez klienta tylko czeka. Pracuje drugi, poza Jobem, który ma to samo wejście i wyjście. Sam kończy sesję, gdy klient albo proces czekający zniknie. Uruchamia go krótko żyjący pomocnik, żeby zabicie całego drzewa procesów klienta też go nie objęło. Gdy Windows nie pozwala opuścić Joba albo uruchomić drugiego procesu, debugger działa mimo to i ostrzega przy `attach`. Ostrzega w każdym Jobie, bo z kilku zagnieżdżonych Windows opisuje tylko najbliższy, a program może zginąć także z zewnętrznym.

Odrzucony wariant: debugger zostaje w procesie klienta, przy jego śmierci Windows zostawia program, a osobny strażnik przywraca kod. Między śmiercią debuggera a naprawą program trafiałby na pułapki, których nikt nie obsługuje, i kończył się błędem. Strażnik musiałby też znać wszystkie pułapki, a dziś zna je tylko `process`.

Skutek: w Menedżerze zadań są dwa procesy debuggera. Zabicie czekającego odłącza program, zabicie pracującego nadal go kończy.
