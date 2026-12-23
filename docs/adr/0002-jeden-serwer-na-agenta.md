# Jeden serwer na agenta, bez wspólnej usługi i bez własnej blokady programu

Status: przyjęte 22.12.2026.

Każdy agent uruchamia własny proces debuggera, rozmawiający przez stdin i stdout. Awaria kończy jedną sesję, nie ma portu ani uwierzytelniania. Projektujemy dla jednego debugowanego programu naraz. Jeśli program nie może działać w dwóch egzemplarzach, sam odrzuca drugi, dlatego debugger nie ma własnej blokady. Wspólna usługa dałaby kolejkę agentów, ale jej awaria zatrzymałaby wszystkich, a kolejki nikt teraz nie potrzebuje.
