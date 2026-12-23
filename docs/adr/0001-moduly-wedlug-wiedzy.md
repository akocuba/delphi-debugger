# Moduły według wiedzy, a nie jeden automat

Status: przyjęte 22.12.2026.

Dzielimy debugger na `symbols`, `values`, `session`, `process` i `server`. `session` określa interfejs `Debuggee`, a `process` go spełnia, więc zasady debugowania nie znają Windows. Rozważaliśmy jeden automat bez wejścia i wyjścia. Lepiej pokazuje kolejność zdarzeń, ale każdy odczyt obiektu rozbija na stany pośrednie. Logikę wątków przy pułapce celowo trzyma `process`, choć przez to testuje ją tylko prawdziwy proces.
