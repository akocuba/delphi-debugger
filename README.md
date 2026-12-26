# Debugger Delphi dla agentów

Pozwala agentowi AI obserwować program Delphi Win32: zatrzymać go w wybranej linii, przeczytać zmienne i zobaczyć, kto wywołał bieżącą procedurę. Agent rozmawia z debuggerem przez [MCP](https://modelcontextprotocol.io). Debugger tylko czyta: nie zmienia zmiennych programu, jego pliku exe ani źródeł. Zapisuje jeden własny plik, [listę tego, czego nie umiał pokazać](#lista-braków).

**Stan: etap 3 odebrany.** Dla list liczb, tekstów, kwot i rekordów debugger podaje na razie tylko liczbę elementów i ich typ, a część rekordów w parametrach pozostaje „nieznana”. Działa uruchomienie, podłączenie, breakpointy, kroki, pauza, lista wyjątków, stos wywołań oraz zmienne każdej procedury na stosie i jej modułu. Działają też ścieżki przez pola i elementy, na przykład `Item.FPrice` albo `Items[2].FName`. Czytelne typy to liczby, znaki, `string`, `AnsiString`, wyliczenia, zbiory, rekordy, tablice stałe i dynamiczne, obiekty, listy `TList`, `TList<T>` i `TObjectList<T>` z obiektami, daty w polach oraz parametry `var` tych typów. `Variant`, `WideString`, `ShortString`, wskaźniki metod i interfejsy pozostają „nieznane” z podanym powodem.

## Czego nie widzi

- JavaScriptu ani stron w webview. Widzi kod Delphi jednego procesu, bez procesów potomnych.
- Programów 64-bitowych i programów bez informacji TD32.
- Kodu w osobnych pakietach BPL i bibliotekach DLL.

## Użycie

Program musi być zbudowany w Delphi z włączonym *Project Options, Linking, Debug information* i wyłączoną optymalizacją. Z optymalizacją część zmiennych żyje w rejestrach albo na stosie bez ramki i jest wtedy „nieznana”. Czy plik się nadaje, sprawdza polecenie, które go nie uruchamia:

```powershell
delphi-debugger.exe check-exe C:\Projekt\Program.exe
```

Raport zawiera tylko tak, nie i liczby, bez nazw z programu. Gdy informacji TD32 nie da się odczytać, wymienia wszystkie takie miejsca: powód, tabelę, rekord, sprawdzaną wartość i granicę. Podaje też rozmiary tabel i czas odczytu każdej z nich. Liczby, która może być kawałkiem tekstu, nie pokazuje.

Dwuklik na `delphi-debugger.exe` niczego nie debuguje. Otwiera okno z wyjaśnieniem i gotową konfiguracją dla VS Code, które czeka na Enter. Klient MCP i skrypt, który uruchamia plik bez argumentów w swoim oknie lub przez potok, dostają od razu błąd i kod 2. Skrypt, który otwiera mu osobne okno, wygląda jak dwuklik.

Klient MCP uruchamia serwer z argumentami:

| Argument | Znaczenie |
|---|---|
| `--program PLIK.exe` | program, który agent może uruchomić lub do którego może się podłączyć. Można powtórzyć |
| `--sources KATALOG` | źródła, tylko do ostrzeżenia, że plik jest nowszy niż program |
| `--unattended-seconds 60` | jak długo program może stać, gdy nikt o to nie zapytał. Nie dotyczy zatrzymania po `start` |

### Narzędzia

| Narzędzie | Działanie |
|---|---|
| `start` | uruchamia program i zatrzymuje przed pierwszą instrukcją |
| `attach` | podłącza się do działającego programu, także bez okna |
| `set_breakpoint`, `remove_breakpoint` | breakpoint w linii pliku źródłowego |
| `continue` | wznawia i od razu wraca. Z `stop_on_exception` program stanie też na wyjątku w naszym kodzie |
| `pause` | zatrzymuje działający program tam, gdzie jest |
| `step` | krok od breakpointu lub poprzedniego kroku: `over` do następnej linii, `into` także do naszej procedury wywołanej wprost z tej linii, `out` do naszej procedury, która wywołała bieżącą |
| `wait` | czeka na zatrzymanie najwyżej 30 s, oddaje też wcześniejsze |
| `stack` | kto wywołał bieżącą procedurę. Numer mają procedury ze źródłami. `thread` wybiera inny wątek |
| `variables` | zmienne procedury i jej modułu. Z `name` jedna wartość dokładniej: ścieżka przez pola i elementy, wszystkie pola obiektu, do 100 pól rekordu lub elementów tablicy albo listy, dłuższy tekst. `from` oddaje dalszą część. `frame` to numer ze `stack` wywołanego bez `thread`, a gdy go nie ma, najbliższa procedura ze źródłem |
| `status` | stan, breakpointy, ostatnie wyjątki i liczby do raportu, w tym pominięte miejsca pliku exe i liczba wartości „nieznanych” z powodami |
| `end` | kończy sesję |

### Gdy program stoi, a agent go nie puszcza

Najpierw poproś agenta o `continue` albo `end`. Jeśli nie odpowiada:

| Co robisz | Co się stanie |
|---|---|
| Zamykasz VS Code | Debugger się odłącza, a program działa dalej. Program uruchomiony przez `start` zostaje zamknięty. Gdy `attach` ostrzegał, że program może zginąć razem z klientem, licz się z jego końcem |
| Zabijasz program | Sesja się kończy, a niezapisane dane programu przepadają. Uruchom go ponownie, a agent wywoła `attach` i ustawi breakpointy od nowa |
| Zabijasz `delphi-debugger.exe` | **Program zwykle też się kończy.** W Menedżerze zadań są dwa takie procesy: zabicie pracującego kończy program, zabicie czekającego tylko go odłącza. Nie widać, który jest który |

### Zasady, które warto znać

- **Program po sesji zostaje taki, jak przed nią.** `end` zamyka program uruchomiony przez `start`, a od podłączonego się odłącza. Tak samo dzieje się, gdy klient zamknie wejście debuggera, nagle zniknie albo zabije uruchomiony przez siebie proces. Dlatego debugger ma dwa procesy: jeden czeka, drugi pracuje poza zasięgiem klienta ([dlaczego](docs/adr/0005-debugger-poza-procesem-klienta.md)). Gdy Windows na to nie pozwala, `attach` ostrzega, że program może zginąć razem z klientem. Ostrzeżenie bywa na wyrost, bo Windows nie mówi wszystkiego o grupach procesów, z których nie da się wyjść.
- **Awaria pracującego procesu debuggera kończy program**, także podłączony. Inaczej zostałyby w nim zmienione instrukcje, a program padłby później w przypadkowej chwili.
- **Gdy Windows odmówi jednej operacji**, debugger ponawia ją sam. Dopóki się nie uda, `status` mówi, że program może stać, i podaje powód. Jeśli po zniknięciu klienta nie da się odłączyć, debugger kończy pracę, a Windows zamyka program.
- **Stos mówi, czego nie wie.** Procedury bibliotek często nie zostawiają śladu, po którym widać, kto je wywołał. Debugger szuka wtedy pasującego wywołania w pamięci stosu. Znalezione ma dopisek „prawdopodobne”, a miejsce, w którym coś mogło zniknąć, jest oznaczone jako luka. Za luką wywołania i zmienne mogą być nieprawdziwe, bo stary adres albo przypadkowa liczba na stosie wygląda czasem jak prawdziwe wywołanie. Bez znaku może zniknąć procedura, którą wywołał Windows i która sama wywołała Windows. Zwykle nie ma ona własnej ramki. Gdy kod Windows przypadkiem trzyma w rejestrze adres starej ramki, bez znaku może też pojawić się wywołanie, które już się skończyło.
- **Błąd z okienkiem też zostaje na liście.** Zanim program pokaże komunikat, procedura z błędem zniknie ze stosu. Dlatego debugger zapisuje pięć ostatnich wyjątków w chwili zgłoszenia: klasę, tekst i najbliższą naszą linię. Podaje je `status` w każdej chwili, a `pause`, `wait` i `step` po zatrzymaniu lub końcu programu.
- **Wyjątek zatrzymuje program tylko na życzenie**, bo wiele z nich program sam obsługuje. Zawsze zatrzymuje dopiero taki, którego program nie obsłużył. `stop_on_exception` pomija wyjątki, które nie mają na stosie naszej linii. Główny blok w `.dpr` się nie liczy, gdy między nim a wyjątkiem jest Windows, bo leży pod każdym kliknięciem.
- **Długi krok nie blokuje programu.** `step` czeka na wynik do 5 s. Linia, która otwiera okno, skończy się dopiero po jego zamknięciu, więc odpowiedź mówi, że krok trwa. Można wtedy klikać i pytać przez `wait`, a `pause` odwołuje krok. Zwykłą linię debugger wykonuje instrukcja po instrukcji, a inne wątki wtedy stoją. Gdy trwa to ponad 0,1 s, na przykład w pętli zapisanej w jednej linii, puszcza program i czeka na dowolną inną linię tego samego wywołania albo na powrót do wołającego. Odpowiedź uprzedza wtedy, że krok mógł minąć bliższą linię.
- **Krok kończy się w swoim wywołaniu i wątku.** Głębsze wywołania tej samej procedury i inne wątki go nie kończą. Wcześniej kończy go breakpoint w dowolnym wątku, także w tej samej linii przy następnym obrocie pętli, wyjątek w tym samym wątku, także obsłużony, i wyjątek nieobsłużony w każdym. Obsłużone wyjątki innych wątków są tylko wymienione w odpowiedzi.
- **Krok w środek linii ma dopisek.** Gdy program pomija gałąź `if`, trafia czasem za jej instrukcję, ale jeszcze w obręb tej samej linii. Zatrzymanie pokazuje wtedy linię, która się nie wykonała. Odpowiedź mówi, że nie dowodzi to spełnienia warunku.
- **`into` nie wchodzi do naszego kodu przez bibliotekę**, na przykład przez `Sort`. Odpowiedź o tym przypomina, a w takiej procedurze trzeba ustawić breakpoint.
- **`out` przy luce na stosie** czeka u wszystkich możliwych naszych wołających i staje u tego, do którego program naprawdę wróci. Gdy na stosie nie ma naszego wołającego, program działa dalej. Jeśli na stosie nie ma też pewnej procedury biblioteki, bo procedurę wywołał wprost Windows, krok kończy się od razu, bez czekania na jej koniec.
- **Lista wyjątków jest pełna od Windows 10.** W starszym może zabraknąć wyjątku zgłoszonego dokładnie w chwili pauzy lub przechodzenia breakpointu.
- **Tekst wyjątku pochodzi z programu**, więc może zawierać dane użytkownika. Nie ma go w części „Do raportu”.
- **Pauza pokazuje główny wątek**, bo to on obsługuje okna. Pod stosem są inne wątki z naszym kodem.
- **Nazwa znaczy to samo, co w kodzie.** Najpierw zmienna lokalna, potem pole `Self`, potem zmienna modułu. Gdy kilka bloków ma zmienną o tej samej nazwie, widać wszystkie. Debugger czyta tylko pola. Właściwość może uruchamiać kod programu, więc jej nie oblicza. Mówi za to, które pole ona czyta albo która metoda liczy jej wartość. Pole o podobnej nazwie może mieć wtedy inną wartość. Gdy klasy potomne mają własną metodę o nazwie gettera, odpowiedź podaje wszystkie, bo getter może być wirtualny. Gdy klasa potomna ma pole o tej samej nazwie, odpowiedź mówi, z której klasy właściwość czyta. Właściwość rekordu, która może czytać jego pierwsze pole, zostaje bez źródła, bo tak samo jest zapisana właściwość tylko do zapisu. Lista zmiennych bez `name` ma te same uwagi o nazwach, co pytanie o jedną z nich. Ostrzega też, gdy pole `Self` zasłania w kodzie pokazaną zmienną modułu. Jednakowa uwaga o kilku nazwach zajmuje jeden wiersz. Gdy w kodzie nazwa znaczy właściwość lub metodę, a debugger znalazł pod nią pole przodka albo zmienną modułu, odpowiedź to mówi.
- **Wewnątrz `with` podaj pełną ścieżkę.** Plik exe nie zapisuje, że linia leży w `with Item do`, więc `FPrice` nie znaczy tam dla debuggera `Item.FPrice`.
- **Procedura zagnieżdżona używa też zmiennych procedury zewnętrznej**, a debugger ich w niej nie czyta. Sprawdza jednak, czy procedura zewnętrzna albo jej `Self` ma podaną nazwę. Jeśli tak, odpowiedź podaje nazwę tej procedury, a wartość pokaże pytanie z jej numerem w `frame`.
- **Stałą z typem z wnętrza procedury** plik exe zapisuje bez nazwy tej procedury. Debugger przypisuje ją procedurze, której kod zawiera jej adres. Gdy tę samą nazwę ma też coś innego, odpowiedź mówi, na czym oparto wybór. Dopisek „nie wiadomo której” pojawia się, gdy adres niczego nie dowodzi, bo może też oznaczać sąsiednią daną, co zdarza się przy tablicach, i gdy stałej używa procedura zagnieżdżona w bieżącej albo ją otaczająca.
- **Pola pochodzą z klasy, którą obiekt naprawdę ma**, nie z typu zmiennej. Debugger bierze jej opis tylko wtedy, gdy zgadzają się nazwa, moduł i rozmiar. Inaczej wymienia klasę, której pola są nieznane, i pokazuje pola pozostałych. Gdy taka klasa może mieć własne pole o nazwie z pytania, odpowiedź to mówi.
- **Zmienna przed pierwszym przypisaniem ma przypadkową wartość z pamięci.** Debugger tego nie wykryje, trzeba sprawdzić w źródle, czy linia z przypisaniem już się wykonała. Przykład to `Result` na początku funkcji.
- **Rekord w parametrze bywa adresem.** Delphi kładzie w miejscu parametru albo rekord, albo tylko jego adres, a plik exe tego nie podaje. Debugger rozstrzyga to po pierwszych instrukcjach procedury. Bez dowodu rekord jest „nieznany”.
- **Parametr `var` bywa polem obiektu, którego już nie ma.** Dlatego wartość spoza stosu i spoza zmiennych programu ma dopisek „nie potwierdzono”, także gdy jest dobra. Dotyczy to też rekordów przekazanych przez adres.
- **Interfejs jest „nieznany”.** Wskazuje środek obiektu, a debugger odczytuje obiekty tylko od początku.
- **Brak długości to brak elementów.** Tablica przekazana jako `array of` jest „nieznana”, bo plik exe nie mówi, gdzie leży jej długość. Tablica dynamiczna wyliczeń podaje czasem tylko liczbę elementów, bo wyliczenie z Windows zajmuje więcej bajtów, niż mówi jego opis.
- **Lista pokazuje elementy, nie swoje pola.** `Items[2].FName` działa także na liście i na własnej klasie po `TObjectList`. Niektóre programy zapisują nazwy list bez modułu. Wtedy listę Delphi odróżnia od obcej pole `FListHelper`. Debugger pokazuje tyle elementów, ile lista ma teraz, bo dalej leżą stare adresy. Każdy obiekt ma własny dopisek o zwolnieniu. Lista liczb, tekstów lub rekordów podaje na razie tylko liczbę elementów i ich typ. Zwykła `TList` nie mówi, co trzyma. Debugger rozpoznaje obiekty po początku ich pamięci i mówi o tym w odpowiedzi, bo rekord, który zaczyna się od wartości typu `TClass`, wygląda tak samo. `TObjectList` tego dopisku nie ma.
- **Lista może być w trakcie zmiany**, gdy program stanął, a inny wątek właśnie ją zmieniał. Debugger pokazuje wtedy to, co jest w pamięci: podczas `Insert` jeden element może być widoczny dwa razy, a podczas `Delete` może jeszcze być widoczny usuwany zamiast ostatniego. Poza tablicę listy nie wychodzi, a tablicę już zwolnioną podaje jako „nieznaną”.
- **Data jest pewna tylko w polu klasy.** Plik exe nazywa datę zwykłą liczbą `Double`. Typy pól podaje sam program, więc pole `TDateTime` widać jako datę. `TDate` z godziną i `TTime` z datą mają dopisek, bo przez taką różnicę dwa „te same” dni nie są równe. Zmienna i pole rekordu nie mają takiego opisu. Przy liczbie, która pasuje do lat 1980–2099, stoi więc podpowiedź „jako data”.
- **`AnsiString` ma stronę kodową.** Debugger czyta 1250 i UTF-8. Z innych jednobajtowych pokazuje znaki ASCII, a resztę jako `�` z numerem strony. Gdy strona zapisuje znak na kilku bajtach albo układa litery inaczej niż ASCII, `�` stoi wszędzie tam, gdzie znak nie jest pewny.
- **Niesprawdzone na prawdziwym programie:** zmienne przejęte przez metodę anonimową, tablica `array[0..MaxInt]` używana przez wskaźnik i zmienna z bloku, który już się skończył.
- **`Extended` ma więcej cyfr niż `Double`.** Gdy cyfry giną, jest dopisek „zaokrąglone do Double”.
- **Obiekt i tekst po zwolnieniu mają dopisek.** Delphi zostawia w pamięci stare bajty, więc zwolniony obiekt wygląda jak żywy. Dopisek ma też wartość, do której droga prowadzi przez zwolniony obiekt, i odmowa oparta na takiej pamięci, na przykład „jest nil” albo „nie ma elementu [5]”. Debugger sprawdza zapis menedżera pamięci Delphi i dopisuje „pamięć już zwolniona”. Gdy zapis nie jest jasny, na przykład przy innym menedżerze pamięci albo gdy wątek stanął w środku jego pracy, dopisek brzmi „nie potwierdzono”. Jednego nie da się wykryć: gdy program zajął to samo miejsce nowym obiektem, widać nowy. Tablica dynamiczna nie ma w pamięci swojego typu, więc na miejscu zwolnionej może być widać tablicę innych wartości.
- **Wpis linii z adresem za końcem sekcji jest pomijany.** Reszta pliku działa. Pytanie o tę jedną linię mówi, że jej adresu nie da się odczytać. Numer linii w całym jej module ma dopisek „numer linii niepewny”, bo kod pominiętej linii wygląda jak dalszy ciąg poprzedniej, a krok na niej nie stanie. Procedura tego modułu, dla której nie ma żadnej linii, wygląda jak biblioteka. Na stosie ma wtedy dopisek „może mieć źródło”, krok `into` i `out` mówi, że mógł ją minąć, a miejsce wyjątku za nią jest „prawdopodobne”. Inne moduły, także z linią o tym samym numerze, dopisku nie mają. Każde inne uszkodzenie nadal odrzuca cały plik.
- **Odmowa breakpointu podaje najbliższe linie, na których naprawdę da się go ustawić**, z nazwą procedury. Linia z innej procedury albo z innej gałęzi `if` może się w ogóle nie wykonać. Gałęzi debugger nie zna.
- **Breakpoint powstaje tylko w kodzie zgodnym z plikiem.** Gdy pamięć programu ma w tym miejscu inny bajt, debugger odmawia.
- **Program uruchomiony przez `start` działa trochę inaczej niż zwykle.** Windows daje mu wtedy stertę do debugowania, więc niezainicjowane dane mogą mieć inne wartości. `attach` tego nie zmienia.
- **Zatrzymany program nie odpowiada na klikanie.** Jeśli narzędzie klikające czeka na okno, agent nie może zapytać debuggera. Dlatego po 60 s bez pytania, także po `pause`, debugger zapisuje stos ze zmiennymi najwyżej pięciu procedur i wznawia program. Zapis oddaje następne `wait`. Gdy pytanie przyjdzie tuż po takim wznowieniu, ten sam przebieg linii może zatrzymać się drugi raz i podnieść licznik trafień. Każde pytanie zadane wcześniej wyłącza ten limit dla danego zatrzymania, a odpowiedź mówi, że program stoi. Tak samo działa `step`, którego odpowiedź podaje zatrzymanie. Program, który po `start` stoi przed pierwszą instrukcją, czeka bez limitu.
- **Program na innym koncie, np. usługa**, wymaga debuggera uruchomionego jako administrator.

## Architektura

```mermaid
flowchart TD
  server["server: rozmowa z agentem"] --> session["session: zasady debugowania"]
  server --> process["process: Windows"]
  server --> symbols["symbols: plik exe"]
  process -->|"spełnia Debuggee"| session
  session --> values["values: dane Delphi"]
  session --> symbols
  values --> symbols
```

Strzałka znaczy „zna”. Zasady debugowania nie znają Windows: `session` mówi, czego potrzebuje od programu (interfejs `Debuggee`), a `process` to spełnia. Każdy moduł jest osobnym pakietem, więc niedozwolona zależność się nie skompiluje.

| Moduł | Wie | Ukrywa |
|---|---|---|
| [`symbols`](crates/symbols/src/lib.rs) | co plik exe mówi o swoich źródłach | format TD32. Sprawdza cały plik raz, późniejsze pytania nie kończą się błędem formatu |
| [`values`](crates/values/src/lib.rs) | co znaczą bajty w pamięci programu Delphi | układ tekstów, klas i wyjątków, [drogę do pola obiektu](crates/values/src/object.rs), [tablice](crates/values/src/array.rs), [listy](crates/values/src/list.rs), [typy pól znane programowi](crates/values/src/declared.rs), [zapis menedżera pamięci](crates/values/src/heap.rs). Niepewna wartość jest „nieznana” z powodem, nigdy zerem |
| [`session`](crates/session/src/lib.rs) | co wolno w danym stanie i co znaczy zdarzenie | breakpointy, ich wyciszanie, sposób zakończenia, [znaczenie nazwy w danym miejscu](crates/session/src/look_up.rs), [odtwarzanie stosu](crates/session/src/stack.rs), [koniec kroku](crates/session/src/step.rs), [lista wyjątków](crates/session/src/exceptions.rs) |
| [`process`](crates/process/src/program.rs) | jak Windows debuguje programy Win32 | wątki, pułapki, kolejność zdarzeń. Jedyny `unsafe` jest w [`win32.rs`](crates/process/src/win32.rs) |
| [`server`](crates/server/src/server.rs) | jak rozmawiać z agentem | MCP, teksty odpowiedzi, samoczynne wznowienie, [lista braków](crates/server/src/gaps.rs), [praca poza procesem klienta](crates/server/src/apart.rs) |
| [`fixtures`](crates/fixtures/src/lib.rs) | jak zbudować dane do testów | tylko dla testów |
| [`sample-program`](crates/sample-program/src/lib.rs) | jak wygląda procedura Delphi w kodzie maszynowym | program Win32, który debugują testy |

### Jedna droga przez moduły

```mermaid
sequenceDiagram
  participant A as Agent
  participant V as server
  participant S as session
  participant Y as symbols / values
  participant P as process
  A->>V: set_breakpoint, linia 12
  V->>S: set_breakpoint
  S->>Y: find_line
  Y-->>S: adres
  S->>P: insert_trap
  A->>V: wait
  P-->>S: TrapHit
  S-->>V: zatrzymany
  V-->>A: procedura i linia
  A->>V: variables
  S->>Y: scope_at, show
  Y->>P: read
  V-->>A: Count = 21
```

Najtrudniejsze miejsce to `resume` w [`program.rs`](crates/process/src/program.rs). Pod breakpointem leży oryginalna instrukcja. Żeby ją wykonać, trzeba na chwilę zdjąć pułapkę, a wtedy inny wątek mógłby przejść bez zatrzymania. Dlatego pozostałe wątki stoją przez tę jedną instrukcję. Gdy któryś z nich zdążył zgłosić wyjątek, debugger prosi Windows o ponowienie zgłoszenia później, co umie dopiero Windows 10. Tak samo krok wykonuje pojedyncze instrukcje naszej procedury. Przez wywołania przechodzi inaczej: stawia pułapkę za wywołaniem i puszcza wszystkie wątki, bo wywołana procedura może na któryś czekać.

`Debuggee` nie ma zapisu pamięci ani rejestrów. Zakaz zmieniania programu wynika więc z interfejsu, nie z uwagi programisty.

Pojęcia: [GLOSSARY.md](docs/GLOSSARY.md). Decyzje i odrzucone warianty: [docs/adr](docs/adr).

## Lista braków

Gdy debugger czegoś nie umie pokazać, dopisuje wiersz do `%LOCALAPPDATA%\delphi-debugger\braki.txt`. Lista zostaje po zamknięciu klienta i służy do rozwoju debuggera.

- **Są w niej nazwy z badanego programu**: procedura, plik, linia, zmienna lub pole, klasa i typ, a także zapytana ścieżka. **Nie ma wartości zmiennych.** Z nawiasów znika numer elementu, a pytanie, które nie jest nazwą, zapisuje się jako `?`. Słowo wpisane przez agenta w miejsce nazwy, także kilka połączonych kropką, zostaje, nawet gdy jest wartością.
- **Nic nie jest wysyłane.** Agent nie dowiaduje się o pliku ani z odpowiedzi, ani ze `status`.
- **To samo miejsce ma jeden wiersz w sesji**, a drugi, gdy agent zapytał o nie wprost. Kolumna `pytanie` jest wtedy wypełniona.
- **Pusta lista nie znaczy, że niczego nie brakuje.** Nie ma w niej fałszywych wartości bez znaku, powolnych odpowiedzi, funkcji, których debugger nie ma, ani pytań, których agent nie zadał. Pamięć zwolniona lub nieczytelna nie jest brakiem.
- **Gdy zapis się nie uda**, debugger działa dalej i raz pisze o tym w swoim wyjściu błędów, które klient pokazuje człowiekowi. Odpowiedź czeka na plik najwyżej 0,1 s. Po 1 MB lista przestaje rosnąć: przenieś ją lub usuń.

Zestawienie bez nazw, na przykład do wyniesienia:

```powershell
Import-Csv "$env:LOCALAPPDATA\delphi-debugger\braki.txt" -Delimiter "`t" -Encoding UTF8 | Group-Object powod, td32 -NoElement | Sort-Object Count -Descending | Format-Table Count, Name -AutoSize
```

## Rozwój

Potrzebne są Windows, Rust z narzędziami MSVC i Python 3. Wersję Rusta i cel Win32 dobiera `rust-toolchain.toml`.

```powershell
python tools/check.py
```

To samo polecenie działa w CI. Sprawdza format, Clippy, granice modułów, `unsafe`, tę tabelę modułów, okno po dwukliku i testy, a na końcu podaje liczbę testów wykonanych i pominiętych. `--deny` dodaje kontrolę licencji i podatności.

Testy nie potrzebują Delphi. Nie piszą też do folderu użytkownika: `.cargo/config.toml` podstawia własny `LOCALAPPDATA` wszystkiemu, co uruchamia `cargo`, więc `cargo test` wywołuj z folderu repozytorium. Część z nich wymusza odmowy Windows przez opcję `faults` pakietu `process`, której gotowy program nie zawiera. Pozostałe debugują prawdziwy proces Win32, do którego [`fixtures`](crates/fixtures/src/sample.rs) dopisuje informacje TD32. Test na plikach z Delphi jest domyślnie pominięty:

```powershell
$env:DELPHI_TEST_FILES = "C:\folder"; cargo test -p symbols --test delphi -- --ignored
```

Trzy testy losowe sprawdzają reguły, których złamania nikt by nie zauważył: [stos](crates/session/tests/stack.rs), [wartości](crates/values/tests/random.rs) i [numery linii](crates/symbols/tests/lines.rs) są prawdziwe, oznaczone albo nieznane. Dłuższy przebieg:

```powershell
$env:ROUNDS = "40000"; cargo test --release -p values --test random
```

Pliki do przeniesienia na inny komputer tworzy `python tools/package.py`. CI robi to samo dla każdego commitu w `main` i podaje sumy SHA256.
