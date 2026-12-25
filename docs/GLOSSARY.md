# Debugger Delphi

Język debuggera, który pozwala agentowi obserwować program Delphi. W nawiasie nazwa używana w kodzie.

## Program i sesja

**Program** (`Debuggee`):
Działająca aplikacja Delphi, którą obserwujemy. Uruchamia ją debugger albo już działa.
_Unikaj_: proces docelowy, aplikacja, target

**Sesja** (`Session`):
Obserwacja jednego **Programu** od uruchomienia lub **Podłączenia** do **Zamknięcia**, **Odłączenia** lub samodzielnego końca.
_Unikaj_: połączenie, debugowanie

**Podłączenie** (`Attach`):
Początek **Sesji** z **Programem**, który już działa.
_Unikaj_: dołączenie, przejęcie

**Zamknięcie** (`Close`):
Koniec **Sesji**, w którym debugger natychmiast kończy **Program**.
_Unikaj_: stop, zatrzymanie

**Odłączenie** (`Detach`):
Koniec **Sesji**, po którym **Program** działa dalej bez debuggera.
_Unikaj_: rozłączenie

## Zatrzymywanie

**Zatrzymanie** (`Stopped`):
Chwila, w której wszystkie wątki **Programu** stoją i można czytać zmienne. Ma numer i powód.
_Unikaj_: pauza jako nazwa stanu, koniec

**Breakpoint** (`Breakpoint`):
Życzenie agenta, by **Program** stanął w podanej linii.
_Unikaj_: punkt przerwania, pułapka

**Pułapka** (`trap`):
Zmieniony bajt kodu, który realizuje **Breakpoint** lub krok. Jeden **Breakpoint** może mieć kilka **Pułapek**.
_Unikaj_: breakpoint, 0xCC w rozmowie z użytkownikiem

**Zapis zatrzymania** (`snapshot`):
Powód zatrzymania, **Stos** i zmienne najbliższych procedur ze źródłami zachowane, gdy nikt nie zapytał o **Zatrzymanie** i **Program** wznowiono.
_Unikaj_: log, zrzut pamięci

**Pauza** (`Pause`):
Powód **Zatrzymania**, gdy agent zatrzymał działający **Program** bez **Breakpointu**.
_Unikaj_: wstrzymanie

**Krok** (`Step`):
Wykonanie **Programu** do następnej linii tej samej procedury (`Over`), do procedury wywołanej z tej linii (`Into`) albo do wołającego (`Out`). Należy do jednego wątku i jednego wywołania.
_Unikaj_: single step, trace

**Wyjątek** (`Exception`):
Błąd zgłoszony przez **Program**, zapisany z miejscem w chwili zgłoszenia. **Program** może go sam obsłużyć.
_Unikaj_: awaria, crash

**Wyjątek nieobsłużony** (`is_unhandled`):
**Wyjątek**, którego nie obsłużył nikt w **Programie**, więc **Program** zaraz się zakończy. Błąd pokazany w okienku nim nie jest.
_Unikaj_: krytyczny

## Czytanie

**Symbole** (`Symbols`):
Wiedza z pliku exe: linie, procedury, zmienne i typy.
_Unikaj_: mapa, debug info

**Pominięty wpis** (`LostLine`):
Wpis linii w pliku exe, którego adres leży za końcem sekcji. Plik i numer linii są w nim czytelne. Zawsze widoczny w odpowiedziach o jego module.
_Unikaj_: uszkodzona linia, brak kodu

**Wejście do procedury** (`prologue`):
Kilka pierwszych instrukcji, zanim powstanie **Ramka**. Zmienne są wtedy nieczytelne.
_Unikaj_: prolog

**Ramka** (`Frame`):
Miejsce na parametry i zmienne jednego wywołania procedury.
_Unikaj_: poziom, rekord aktywacji

**Stos** (`Stack`):
Wywołania procedur, które doprowadziły do bieżącego miejsca, od najbliższego.
_Unikaj_: ślad, backtrace

**Wywołanie prawdopodobne** (`is_certain` = false):
Wywołanie, którego nie dowodzi **Ramka**, tylko adres znaleziony w pamięci stosu.
_Unikaj_: niepewny, zgadywany

**Luka** (`gap`):
Miejsce na stosie, w którym mogło zniknąć co najmniej jedno wywołanie. Zawsze widoczna dla agenta.
_Unikaj_: błąd stosu

**Miejsce** (`Place`):
Adres i typ danych w pamięci **Programu**. Z **Miejsca** powstaje wartość.
_Unikaj_: wskaźnik, referencja

**Zwolnione** (`Freed`):
Pamięć, którą **Program** już oddał, choć stare bajty nadal tam leżą. Wartość stamtąd ma dopisek.
_Unikaj_: usunięte, nieważne

**Niepotwierdzone** (`Unconfirmed`):
Pamięć, o której zapis menedżera pamięci nie mówi jasno, że jest zajęta. Wartość stamtąd ma dopisek.
_Unikaj_: niepewne, uszkodzone

**Ścieżka** (`path`):
Nazwa zmiennej, a po niej pola i indeksy prowadzące do **Miejsca**, np. `Item.FNext.FPrice` albo `Items[2].FName`. Nie jest wyrażeniem Pascala i niczego w **Programie** nie uruchamia.
_Unikaj_: wyrażenie

**Lista** (`List`):
Obiekt klasy `TList`, `TList<T>` lub jej potomka, pokazywany przez swoje elementy.
_Unikaj_: kolekcja, tablica

**Odmowa** (`Miss`):
Powód, dla którego **Ścieżka** nie prowadzi do wartości, np. `nil` po drodze. Pochodzi z tej samej pamięci co wartości, więc ma te same dopiski.
_Unikaj_: błąd

**Wątpliwość** (`Doubt`, `NameDoubt`):
Inne znaczenie, które nazwa może mieć w kodzie, np. właściwość albo zmienna procedury zewnętrznej. Zawsze widoczna obok wartości.
_Unikaj_: ostrzeżenie

**Źródło właściwości** (`PropertySource`, `ValueSource`):
Pole, które właściwość czyta, albo metoda, która liczy jej wartość.
_Unikaj_: getter dla właściwości, która czyta pole

**Procedura zewnętrzna** (`Outer`):
Procedura, wewnątrz której zapisano bieżącą. Jej zmienne i `Self` są w bieżącej widoczne.
_Unikaj_: wołający, rodzic

**Stała z procedury** (`constants`):
Stała z typem zapisana wewnątrz procedury. Należy do tej, której kod zawiera jej adres, jeśli ten adres nie może oznaczać sąsiedniej danej.
_Unikaj_: zmienna modułu

**Podpowiedź daty** (`guess`):
Data dopisana do liczby, której typ nie mówi, czy jest datą. Liczba zostaje widoczna.
_Unikaj_: data jako pewnik

**Zmienna tymczasowa** (`temporary`):
Zmienna dodana przez kompilator, z nazwą od `$`, np. `$1`. Nie ma jej w źródle.
_Unikaj_: zmienna ukryta

**Nieznane** (`Unknown`):
Wartość, której nie da się wiarygodnie odczytać, zawsze z powodem. Nie oznacza zera ani `nil`.
_Unikaj_: błąd, puste

**Brak** (`Gap`):
Coś, czego debugger nie umie pokazać, choć program jest w porządku. Trafia do listy braków z nazwami, bez wartości.
_Unikaj_: błąd, nieznane z winy programu, np. pamięć zwolniona
