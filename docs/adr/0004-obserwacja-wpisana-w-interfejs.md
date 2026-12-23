# Zakaz zapisu wynika z interfejsu

Status: przyjęte 22.12.2026.

Agent ma tylko obserwować. `Debuggee` ma `insert_trap` i `remove_trap`, ale nie ma ogólnego zapisu pamięci ani rejestrów. Zwykłe `write` byłoby prostsze i pozwoliłoby później zmieniać zmienne, lecz zakazu pilnowałaby wtedy tylko staranność autorów. Dodanie zapisu w przyszłości wymaga świadomej zmiany tego interfejsu.
