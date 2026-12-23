# Symbole tylko z TD32 w exe

Status: przyjęte 22.12.2026.

Czytamy wyłącznie informację debugową wbudowaną w exe. Zawiera linie, zmienne i typy, i nie może pochodzić z innej kompilacji niż program. Pliki `.map` nie mają zmiennych, a `.rsm` jest opisany tylko częściowo. Skutek: program zbudowany bez TD32 odrzucamy, zamiast debugować go częściowo.
