# A Rust változat ellenőrzése

A 2026. december 20-i összehasonlítás alapja a [GPTTranslator 6.1](release-v6.1.md) forrása, a `11cadcddcb0d8e07bf3c5a41034aad9003b1d3fe` commit. A program neve, verziószáma, ikonja és a normál Windows-adatmappa megmaradt. Ez az összehasonlítás a verziószám módosítása előtti helyi Rust-összeállításra vonatkozik. A kiadott EXE adatait és ellenőrzőösszegét a [v6.2 kiadási jelentése](release-v6.2.md) tartalmazza.

Az alkalmazás korábbi Python-kódját Rust váltotta fel. A szövegfelismerést, a Windows-integrációt és a naplóolvasót is Rust kezeli. A felület a korábbi Qt 6 és Qt WebEngine alapokon működik. A [natív C++ kötés](../native/qt.cpp) kezeli a Qt objektumait és az eseményeket. Az [oldalautomatizálás](../gpttranslator/automation.js) és a JavaScript-tesztek a 6.1-es változattal egyeznek. A kész EXE-hez külön Python-, Rust- vagy Qt-telepítés nem szükséges.

## Ellenőrzési eredmények

| Ellenőrzés | Eredmény |
| --- | --- |
| A 6.1-es változat Python-tesztjei | 462/462 sikeres, 135,001 másodperc |
| JavaScript-tesztek az átírás előtt és után | Mindkét futásban 69/69 sikeres |
| Rust-tesztek | 83 alapértelmezett és 8 külön indított próba sikeres |
| Fejlesztői és csomagolt program | Mindkét változatban 57/57 sikeres ellenőrzés |
| Csomagolt EXE hosszú öntesztje | 285 gyorschat-ciklus, a teljes önteszt 203,882 másodperc |
| A kész EXE ismételt indítása és leállítása | 3/3 sikeres |
| További Windows-ablakpróbák | 7/7 sikeres, a GPU-beállítás váltásával négy fejlesztői és két csomagolt újraindítás, valamint egy külön csomagolt ablakpróba |
| Qt WebEngine | 50 oldal, 55 kérés, mindegyik az elvárt eredményt adta |
| Gyors chat elrendezése | 8/8 méret és állapot egyezett |
| Felületi előnézet | 13/13 egyező képméret, képenként 99,01–99,92% azonos képpont |
| Csomagolt RapidOCR és Windows OCR | Mindkét motor a várt `Hello gamer` szöveget adta |
| Csomagellenőrzés | 119 forrásfájl, 66 beágyazott fájl és az ikon mind a tíz mérete egyezett |

Az eredeti Python-tesztek adják a kiinduló állapotot. A Rust-tesztek több esetet együtt ellenőriznek. A két tesztszám között nincs egyenkénti megfeleltetés. Az azonos bemenetek összehasonlításához a [böngészőoldalak, képek és ablakméretek](../tests/fixtures/README.md) külön is megmaradtak.

Az előnézetek összehasonlítása a böngészőkeretre, a beállításokra és a gyors chatre terjedt ki. A mérés azonos helyen lévő képpontokat számol, a piros, zöld, kék és alfaérték teljes egyezésével. A nyolc gyorschat-állapotnál külön ellenőrzés vonatkozik a panel helyére és méretére, a sorok átfedésére és a `Küldés` gomb magasságára.

## Funkciók ellenőrzése

| Terület | Ellenőrzött működés |
| --- | --- |
| Indítás és profil | A régi `Gamer Translator` adatainak átvétele tesztmappából, meglévő profil megőrzése, hibás beállítások kezelése, fájlzárak és az első ablak aktiválása a második példányból |
| Beállítások | A mezők és kapcsolók kezelése, mentés, alaphelyzet, görgetés, egy- és kétoszlopos megjelenés, visszatérés a böngészőbe |
| Billentyűzet és egér | Az alacsony szintű Windows-figyelők telepítése és eltávolítása saját asztalon, AltGr, Ctrl+Alt, Mouse 4–5, numerikus, média- és funkcióbillentyűk, Qt-esemény Windows-billentyűkód nélkül |
| Képkivágás és vágólap | Csak saját aktiválás után fogadott kép, megszakítás, lejárat, méretkorlát, PNG-adat, várakozó képek, másolás és a másolás kikapcsolása |
| ChatGPT | Kézi prompt, gyors chat, kép és OCR-szöveg küldése helyi oldalra, válaszazonosítás, azonos egymást követő válaszok, régi üzenetek kizárása, késői válasz, időtúllépés és újratöltés |
| Helyreállítás | Hat képbeküldési eset az eredeti képpel, próbálkozási korlát, megszakítás, dupla beküldés kizárása, hibajelzés után ismét használható böngésző |
| Fordítás és begépelés | Utolsó eredmény mentése, elavult fordítás érvénytelenítése, Unicode, fókuszváltás, lenyomott módosítók, részleges billentyűküldés és saját billentyűk felengedése |
| Ablak és háttér | Kicsinyítés, visszaállítás, tálcamenü, dupla kattintás, overlay helye, átlátszósága, lejárata, játékmód, háttérben futó és felfüggesztett lap |
| Mikrofon | Kilenc helyi eset, köztük engedélyezés, tiltás, Enter, Esc, bezárás, kamera, kamera és mikrofon együtt, idegen oldal és címváltás |
| GPU és NVIDIA | A gyorsítás mentése után új folyamat, mindkét beállítással betöltött kezdőoldal, a csomagolt ideiglenes mappa cseréje és eltávolítása, két csak olvasó NVAPI-munkamenet |
| Diagnosztika | Naplózás, forgatás, telített várólista, lemezhiba utáni helyreállás, folyamatmérés, a külön naplóolvasó szűrése és összesítése, a tesztszövegek kizárása a naplóból |

A korábbi program 28 böngészőpróbájából mentett oldalak SHA-256 értékét betöltés előtt ellenőrzi a teszt. A 32 sikeres kérés és a 23 előre várt hibaválasz is egyezett. A böngésző a natív ellenőrzés után a dokumentumban ismét ellenőrzi a lap címét. A helyi próba egy szándékos hálózati kérést még a továbbítás előtt letiltott.

## Szövegfelismerés

| Képsorozat | 6.1 pontos olvasat | Rust pontos olvasat | 6.1 karakterhiba | Rust karakterhiba |
| --- | ---: | ---: | ---: | ---: |
| Eredeti 19 kép | 15 | 19 | 5 | 0 |
| További 15 kép | 12 | 12 | 9 | 8 |
| Összesen | 27/34 | 31/34 | 14 | 8 |

A mérés az első helyre sorolt olvasatot hasonlítja össze az összesen 1066 karakterből álló elvárt szöveggel. Az eredeti képeken a kettős ékezetek, a perjeles parancsok és az aláhúzást tartalmazó nevek felismerése javult. A további 15 kép a javítások után készült. Egyik képen sem nőtt a karakterhibák száma.

Három képen maradt eltérés. A `wait` mintán a kezdő `Ő` helyén `O` szerepelt. A `vowels` mintán a kezdő `Ö` kisbetűs lett. A `coords` mintán a sortörések, a `Z` betű és a `209` szám olvasata tért el. A mintaeredmények a helyi felismerést mérik, a ChatGPT fordításának helyességét nem vizsgálják.

## Ellenőrzési környezet és korlátok

A helyi teszt saját profillal, a Qt `offscreen` felületével, memóriában működő Qt-vágólappal és szimulált médiaeszközökkel futott. A Windows nem engedte külön vágólappal rendelkező ablakállomás létrehozását. A tényleges Windows-vágólap, a képkivágóval végzett kézi kijelölés, a fizikai mikrofon, az aktív játékba történő begépelés és a tartós játékterhelés külön használati próbát igényel. A tálca műveleteit a Qt menüjével, a Windows értesítési területétől elkülönítve ellenőriztük.

A képernyő nélküli futásban a Chromium grafikus környezet létrehozására vonatkozó GLES-üzeneteket írt. Az önteszt ezen a felületen is végigfutott. A valódi `qwindows.dll` ablakok külön Windows-asztalon, az aktív asztal átváltása nélkül futottak. A napló igazolta a lap sikeres betöltését kikapcsolt és bekapcsolt GPU-gyorsítás mellett. Az NVIDIA-profil létrehozását, mentését, visszaállítását és hibakezelését szimulált illesztőprogrammal teszteltük. Az éles illesztőprogram profiljait a próba nem módosította.

Az elkülönített élő próba a nyilvános `chatgpt.com` kezdőoldalt töltötte be. Az oldal eredete, a dokumentum betöltése, az üzenetmező és az automatizálás készenléte rendben volt. Az ellenőrzés során bejelentkezés, élő üzenetküldés, képfeltöltés és hangbeszélgetés nem történt.

## A helyi összehasonlításhoz használt EXE

A `dist\rust\GPTTranslator.exe` mérete 148 093 440 bájt. A [6.1-es kiadásban rögzített EXE](evidence/release-v6.1-checks.json) 381 681 788 bájt volt. A mostani fájl 61,2%-kal kisebb. A Windows-verzióadat 6.1, az Authenticode-állapot `NotSigned`. A helyi fájl SHA-256 ellenőrzőösszege az alábbi.

```text
C6954A258341BA7459B08E6EC1ACB23B9C7EAFE2D3E0E7F76F4C6DF0C2753F1D
```

A hordozhatósági próbában egy szóközös, ékezetes útvonalú mappában csak az EXE volt. A `PATH` csak a Windows és a System32 könyvtárat tartalmazta. A Qt-kötés, a Qt könyvtárai, a WebEngine külön folyamata és az ONNX Runtime az ideiglenesen kibontott csomagból futottak. Python DLL nem töltődött be. Az OCR-próba a külön megadott három modellt használta. Kilépéskor az ideiglenes futtatómappa eltűnt. Az indítás üres belső futtatókörnyezet-azonosítóval is sikerült. Az összeállítás és a tesztelés után mind a 16 figyelt környezeti változó megőrizte az eredeti értékét. Külön hibapróba ellenőrizte a korábban nem létező változók eltávolítását is.

A normál indítás a meglévő `%LOCALAPPDATA%\GPTTranslator` mappát használja. A korábbi példányt előtte a tálcaikonjánál is teljesen zárd be. A `--staging` indítás saját ideiglenes profilt nyit.

A [telepítési útmutató](deployment.md) tartalmazza a futtatási parancsokat. Az [ellenőrzési állomány](evidence/rust-checks.json) a tesztek és a képenkénti összehasonlítás eredményét rögzíti.
