# Why FreeCFD?

<a href="https://dzky23.github.io/freecfd-mesher/"><img src="teaser/poster.webp" width="720" alt="Wind around the Cape Verde islands, computed live in the browser with a lattice-Boltzmann solver"></a>

**[▶ Open the interactive teaser](https://dzky23.github.io/freecfd-mesher/)**: about two minutes, best with sound, works on phones too.

> Something is growing.<br>
> A tool. For open and curious minds.<br>
> To play. To learn. To engineer.
>
> For you. For free. For everyone. Inclusive.
>
> Simple on the surface. Powerful underneath.<br>
> Open standards. Open interfaces.<br>
> Built by humans. Supported by machines.
>
> Stay tuned! Stay curious. And play with the wind!

## What the teaser shows

The trade wind blowing over the Cape Verde islands (16° N, 24° W). Behind each island the air
breaks up into swirling eddies, a von Kármán vortex street, which satellites really photograph
here in the clouds.

The picture is not a video. Your browser computes it live with a small **lattice-Boltzmann flow
solver** (D2Q9 with a Smagorinsky turbulence model) running on the graphics card. When the text
has finished you can play with it:

| Control | What it does |
|---|---|
| **Wind** (dial, top left) | Drag the dial, or simply point: the wind blows from where your mouse or finger is. Arrow keys turn it in 30° steps. The eddies follow within a few seconds. |
| **+ / −** (bottom right) | Zoom in and out. Mouse wheel, pinch and double tap work too; drag to move around. |
| **⌖** | Back to the overview. |
| **Sound** (top right) | Switches the synthesised wind on or off. |

After about five minutes the page fades to black and ends with one last line; reload to
watch it again. Add `?name=Anna` to the link for a personal greeting ("Hello Anna!"). The name stays in the
browser; nothing is sent anywhere. The page starts with a choice of English or German; `?lang=de` or `?lang=en` skips it.

## What FreeCFD is for

Flow simulation (CFD) shows how air and water move: around a bike helmet, through a pipe, over
a roof, past an island. Engineers use it every day. Learning it usually means expensive
licences, closed formats and steep tools.

FreeCFD wants to change that:

- **To play, to learn, to engineer.** One set of tools for a first experiment at school, for a
  university course and for real engineering work.
- **Free and open source.** No licence fees, no lock-in. The code is GPL, the formats are open
  (OpenFOAM, SU2, CGNS, VTK, Gmsh …), so results stay yours.
- **Simple on the surface, powerful underneath.** A guided path for beginners, all the knobs for
  experts, and a project file that makes every result reproducible.
- **Built by humans, supported by machines.** You can describe a case in plain words
  ("inlet left, outlet right, water at 1 m/s") and confirm the suggestions.

**FreeCFD Mesher** is the first piece: it turns a 3D model, CAD file or even a photo into the
mesh a solver needs. Start with the [README](../README.md) or the [examples](../examples).
In a terminal, `freecfd-mesh intro` shows the same kind of flow as ASCII art.

---

## Auf Deutsch

**[▶ Interaktiven Teaser öffnen](https://dzky23.github.io/freecfd-mesher/)** (etwa zwei Minuten,
am schönsten mit Ton).

> Etwas entsteht. Ein Werkzeug. Für offene, neugierige Köpfe.<br>
> Zum Spielen. Zum Lernen. Zum Entwickeln.<br>
> Für dich. Kostenlos. Für alle. Inklusiv.<br>
> Einfach an der Oberfläche. Stark darunter.<br>
> Offene Standards. Offene Schnittstellen.<br>
> Gebaut von Menschen. Unterstützt von Maschinen.<br>
> Bleib dran! Bleib neugierig. Und spiel mit dem Wind!

Der Teaser zeigt den Passatwind über den Kapverden. Hinter jeder Insel bilden sich Wirbel, eine
Kármánsche Wirbelstraße. Das ist kein Video: Dein Browser rechnet die Strömung live mit einem
Lattice-Boltzmann-Löser auf der Grafikkarte. Nach dem Text kannst du mit dem Regler links oben
(oder einfach mit Maus oder Finger) die Windrichtung ändern und mit + und − hineinzoomen.

FreeCFD macht Strömungssimulation frei zugänglich: kostenlos, quelloffen, mit offenen Formaten,
einfach für den Einstieg und stark genug für echte Ingenieursarbeit. Der **FreeCFD Mesher** ist
der erste Baustein: Er macht aus einem 3D-Modell, einer CAD-Datei oder einem Bild das Rechennetz,
das ein Strömungslöser braucht.

---

<sub>Teaser files: [`docs/teaser/`](teaser) (one HTML page, no build step, no external requests).
Terrain: AWS Terrain Tiles (SRTM, ETOPO1). The public version has no music; the sound is
synthesised wind.</sub>
