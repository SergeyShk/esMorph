# El comando esmorph

``` bash
esmorph [opciones] [archivo ...]
```

El comando analiza texto de archivos o de la entrada estándar y escribe los lemas, las categorías y los rasgos de [Universal Dependencies](https://universaldependencies.org/) en uno de cuatro formatos. Se instala con el paquete (`pip install esmorph`) y también se ejecuta como `python -m esmorph`; sin Python, lo instala `cargo install esmorph --features cli`. Cada palabra recibe su análisis más probable en el contexto de su oración, como lo da [`annotate`](analyzer.md#annotate): las palabras de un token multipalabra se analizan por el token. El núcleo en Rust analiza y escribe en un solo hilo, unos 190 mil tokens por segundo, y 1.5 millones con `--no-context`.

``` bash
echo "Dime la verdad del caso." | esmorph
```

```
decir yo el verdad de el caso .
```

## Opciones { #options }

| Opción | Por defecto | Descripción |
| :----- | :---------- | :---------- |
| `-f`, `--format` | `lemmas` | [Formato de salida](#formats): `lemmas`, `conllu`, `tsv`, `jsonl` |
| `-i`, `--input` | `text` | [Entrada](#input): `text`, `tokens`, `conllu` |
| `-d`, `--dictionary` | el diccionario del paquete | Un archivo de diccionario de esMorph, comprobado entero como con [`verify=True`](analyzer.md#parameters) |
| `-w`, `--words` | | Un archivo de [palabras propias](analyzer.md#words): en cada línea una palabra y su modelo separados por un tabulador, y la categoría si el modelo tiene lexemas de varias (varias se separan con comas: `ADJ,NOUN`); la opción puede repetirse |
| `--no-context` | | Ordenar los análisis de una palabra como [`analyze`](analyzer.md#analyze), sin el modelo de contexto: más rápido; para una lista de palabras y un diccionario sin modelo de contexto |
| `-o`, `--output` | la salida estándar | El archivo del resultado; `-` es la salida estándar |
| `-h`, `--help` | | Mostrar la ayuda |
| `-V`, `--version` | | Mostrar la versión |

Los archivos se leen uno tras otro; sin archivos y en lugar de `-` se lee la entrada estándar. La entrada está en UTF-8: un archivo en otra codificación (Latin-1, cp1252, UTF-16) no se analiza, salvo que su primera letra con tilde llegue después de los primeros 64 KiB: entonces se analiza el texto anterior a esa línea hasta su última línea en blanco. Una sola línea con bytes no válidos se analiza con U+FFFD en su lugar. El valor de una opción se escribe aparte o junto: `-f conllu`, `-fconllu`, `--format=conllu`. El texto se analiza por párrafos: un párrafo se escribe en cuanto una línea en blanco o el final de la entrada lo cierra - en una terminal de inmediato, y a una tubería o un archivo cada vez que el comando espera la siguiente línea de entrada, así que se puede mantener abierto y darle texto párrafo a párrafo. Las entradas `tokens` y `conllu` se escriben por oraciones.

Un archivo de palabras propias está en UTF-8; las líneas en blanco y las que empiezan por `#` se omiten, y los espacios alrededor de un campo se ignoran:

```
# new verbs
tiktokear	bloguear
zajo	bajo	NOUN
```

Con él, `esmorph -w words.tsv text.txt` analiza `tiktokeó` como una forma de `tiktokear`, como lo hace [`Analyzer(words=...)`](analyzer.md#words).

En Windows PowerShell 5.1 la redirección `>` y una canalización (`Get-Content text.txt | esmorph`) estropean las letras con tilde: pase el archivo como argumento y escriba el resultado con la opción `-o` (en PowerShell 7 también funcionan). El texto pasado con `echo` en cmd llega en la codificación de la consola: ejecute antes `chcp 65001`.

## Entrada { #input }

- `text` - texto: una línea en blanco termina un párrafo. Los tokens, sus palabras y las oraciones los encuentra el segmentador [anySeg](https://sergeyshk.github.io/anySeg/) según las convenciones de Universal Dependencies: `del` y `al` son dos palabras, y también un infinitivo o un gerundio con clíticos (`dárselo`) y los imperativos frecuentes (`dime`). Un token que el segmentador deja como una sola palabra y cuyo análisis tiene varias recibe esas palabras: `devuélvenos` es `devuelve` + `nos`, el imperativo de `devolver` y un pronombre. Un párrafo de más de 256 KiB se analiza por partes que terminan en un límite de oración, así que la memoria no crece con la longitud de la entrada; sus oraciones pueden entonces diferir un poco de las del texto entero.
- `tokens` - un token por línea, una línea en blanco separa las oraciones; los separadores alrededor del token y todo lo que sigue a una tabulación se ignoran, así que también sirve una tabla con el token en la primera columna. Un token recibe las palabras de su análisis: `dime` es `di` + `me`. Una oración sin línea en blanco se cierra tras 8192 tokens. Las palabras de alrededor de un token cambian su análisis, así que una lista de palabras que no forman una oración se analiza con `--no-context` o con una línea en blanco tras cada palabra; el formato `tsv` da una línea por palabra.
- `conllu` - [CoNLL-U](https://universaldependencies.org/format.html): se rellenan las columnas LEMMA, UPOS y FEATS, mientras que las demás columnas, los comentarios, los tokens multipalabra y los nodos vacíos quedan como están. Un token de una palabra cuyo análisis tiene varias recibe esas palabras, salvo que su oración tenga núcleos, dependencias mejoradas o nodos vacíos o su palabra tenga XPOS o MISC distinto de los espacios tras un token, que las palabras nuevas perderían. Una oración no válida se escribe tal cual en el formato `conllu`, y en los demás se analizan las formas de sus palabras (una oración sin palabras se escribe vacía, así que las oraciones de la salida siguen a las de la entrada); su línea va al mensaje de error, y el resto del archivo se analiza.

``` bash
printf '1\tCasas\t_\t_\t_\t_\t0\troot\t_\t_\n2\tblancas\t_\t_\t_\t_\t1\tamod\t_\t_\n' | esmorph -i conllu -f conllu
```

```
1	Casas	casa	NOUN	_	Gender=Fem|Number=Plur	0	root	_	_
2	blancas	blanco	ADJ	_	Gender=Fem|Number=Plur	1	amod	_	_
```

## Formatos de salida { #formats }

Todos los formatos salvo `jsonl` dan a cada palabra su análisis más probable; `jsonl` escribe todos los análisis de cada token, el más probable primero. Una palabra que nada analiza recibe como lema su forma en minúsculas y la categoría `X`.

### lemmas

Los lemas de las palabras de una oración separados por espacios, una línea por oración; con la entrada `text` los párrafos se separan con una línea en blanco.

### conllu

CoNLL-U como lo escribe anySeg: los tokens multipalabra con sus palabras, los comentarios `sent_id` y `text` y, con la entrada `text`, `newdoc` al comienzo de un archivo, `newpar` al comienzo de un párrafo, `SpaceAfter=No` y `SpacesAfter` en MISC. El resultado es el mismo que el de [`annotate`](analyzer.md#annotate) del texto entero, salvo en los párrafos de más de 256 KiB. El análisis no da árbol sintáctico: con las entradas `text` y `tokens` las columnas HEAD y DEPREL son `_`, así que una herramienta que necesita un árbol, como el script de evaluación de la tarea compartida CoNLL 2018, lee el resultado de `-i conllu` sobre un archivo que lo tiene.

``` bash
echo "Dímelo del mar." | esmorph -f conllu
```

```
# newdoc
# newpar
# sent_id = 1
# text = Dímelo del mar.
1-3	Dímelo	_	_	_	_	_	_	_	_
1	Di	decir	VERB	_	Mood=Imp|Number=Sing|Person=2|VerbForm=Fin	_	_	_	_
2	me	yo	PRON	_	Case=Dat|Number=Sing|Person=1|PrepCase=Npr|PronType=Prs	_	_	_	_
3	lo	él	PRON	_	Case=Acc|Gender=Masc|Number=Sing|Person=3|PrepCase=Npr|PronType=Prs	_	_	_	_
4-5	del	_	_	_	_	_	_	_	_
4	de	de	ADP	_	_	_	_	_	_
5	el	el	DET	_	Definite=Def|Gender=Masc|Number=Sing|PronType=Art	_	_	_	_
6	mar	mar	NOUN	_	Gender=Masc|Number=Sing	_	_	_	SpaceAfter=No
7	.	.	PUNCT	_	PunctType=Peri	_	_	_	_
```

### tsv

La palabra, el lema, la categoría, los rasgos y la probabilidad del análisis separados por tabulaciones, sin encabezado (la probabilidad es la puntuación del modelo de contexto en la oración, como la da [`analyze_sentence`](analyzer.md#analyze_sentence), y con `--no-context`, como la da `analyze`); una línea en blanco separa las oraciones. La probabilidad de una palabra de un token multipalabra es su parte entre los análisis que encajan con el token: el verbo `di` de `dime` entre los análisis con estas palabras, el clítico `la` de `verla` entre los de un pronombre.

``` bash
echo "Dime la verdad." | esmorph -f tsv
```

```
Di	decir	VERB	Mood=Imp|Number=Sing|Person=2|VerbForm=Fin	1
me	yo	PRON	Case=Dat|Number=Sing|Person=1|PrepCase=Npr|PronType=Prs	1
la	el	DET	Definite=Def|Gender=Fem|Number=Sing|PronType=Art	0.9986069820067113
verdad	verdad	NOUN	Gender=Fem|Number=Sing	0.9999956462953765
.	.	PUNCT	PunctType=Peri	1
```

### jsonl

[JSON Lines](https://jsonlines.org/): una oración por línea - el texto (salvo con la entrada `tokens`) y los tokens con todos sus análisis, en el orden que les da [`analyze_sentence`](analyzer.md#analyze_sentence) en la oración, y con `--no-context`, como los da [`analyze`](analyzer.md#analyze): la palabra, el lema, la categoría, los rasgos, la probabilidad, las palabras del token y la [fuente del análisis](analysis.md). Abajo está la línea de una oración formateada para leerla.

``` bash
echo "Vino ayer." | esmorph -f jsonl
```

``` json
{
  "text": "Vino ayer.",
  "tokens": [
    {"word": "Vino", "analyses": [
      {"word": "vino", "lemma": "venir", "pos": "VERB", "feats": {"Mood": "Ind", "Number": "Sing", "Person": "3", "Tense": "Past", "VerbForm": "Fin"},
       "prob": 0.9814651418766075, "words": ["vino"], "source": "dictionary"},
      {"word": "vino", "lemma": "vino", "pos": "NOUN", "feats": {"Gender": "Masc", "Number": "Sing"},
       "prob": 0.013521907878511385, "words": ["vino"], "source": "dictionary"},
      {"word": "Vino", "lemma": "Vino", "pos": "PROPN", "feats": {},
       "prob": 0.005012950244881049, "words": ["Vino"], "source": "rule"}
    ]},
    {"word": "ayer", "analyses": [
      {"word": "ayer", "lemma": "ayer", "pos": "ADV", "feats": {},
       "prob": 0.9991147483178361, "words": ["ayer"], "source": "dictionary"},
      {"word": "ayer", "lemma": "ayer", "pos": "NOUN", "feats": {"Gender": "Masc", "Number": "Sing"},
       "prob": 0.0008852516821639567, "words": ["ayer"], "source": "dictionary"}
    ]},
    {"word": ".", "analyses": [
      {"word": ".", "lemma": ".", "pos": "PUNCT", "feats": {"PunctType": "Peri"},
       "prob": 1, "words": ["."], "source": "rule"}
    ]}
  ]
}
```

## Códigos de salida { #exit-codes }

| Código | Cuándo |
| :----- | :----- |
| 0 | Éxito, también cuando la salida se cierra antes del final (`esmorph text.txt \| head`) |
| 1 | Un archivo de entrada no existe, no se puede leer o no está en UTF-8, una línea no está en UTF-8 (se analiza con U+FFFD), una oración de CoNLL-U no válida; el resto se analiza igualmente |
| 1 | El diccionario no se puede leer o está dañado, no tiene modelo de contexto y no se da `--no-context`, un archivo de palabras propias no se puede leer o tiene una línea errónea (el mensaje da el archivo y la línea), el archivo de salida no se puede crear, el archivo de salida o la salida estándar es un archivo de entrada, el diccionario o un archivo de palabras propias; no se analiza nada |
| 1 | Un error de escritura, la salida estándar cerrada (el comando instalado con cargo la escribe en /dev/null y termina con 0); el análisis se detiene |
| 2 | Opciones no válidas |

Los mensajes de error van a la salida de error estándar.
