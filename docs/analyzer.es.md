# Analizador

``` {.python .signature}
Analyzer(path=None, *, verify=False, words=None)
```

Analizador morfológico: para una forma de palabra busca todos sus [análisis](analysis.md) en un diccionario creado a partir de Wiktionary - el lema, la categoría gramatical y los rasgos de [Universal Dependencies](https://universaldependencies.org/) - y los ordena por probabilidad. Un token que el diccionario no tiene recibe los análisis de unas [reglas](analysis.md#rules), y una palabra desconocida en minúsculas se [adivina](analysis.md#guess). El diccionario se carga al crear el analizador.

Excepciones:

- `FileNotFoundError` - el archivo del diccionario no existe;
- `OSError` - el archivo del diccionario no se puede leer: sin acceso, la ruta es un directorio, una tubería o un dispositivo;
- `ValueError` - el archivo no es un diccionario de esMorph, es de otra versión del formato (un diccionario construido por una versión anterior se construye de nuevo) o está dañado (con `verify=True`, también un archivo creado a propósito), la ruta tiene un carácter NUL, una [palabra propia](#words) no sigue a su modelo;
- `TypeError` - una ruta que no es una cadena ni `PathLike`, `verify` que no es `bool`, `words` que no es un mapeo de cadenas a cadenas o a pares de cadenas.

=== "Código"

    ``` python
    from esmorph import Analyzer

    morph = Analyzer()
    morph.analyze("hablamos")[0]
    ```

=== "Resultado"

    ```
    Analysis(word='hablamos', lemma='hablar', pos='VERB', feats={'Mood': 'Ind', 'Number': 'Plur', 'Person': '1', 'Tense': 'Pres', 'VerbForm': 'Fin'}, prob=0.978261, words=('hablamos',), source='dictionary')
    ```

## Parámetros { #parameters }

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `path` | `str` / `PathLike` | `None` | Ruta al archivo del diccionario; por defecto, el diccionario del paquete |
| `verify` | `bool` | `False` | Comprobar el diccionario entero, para un archivo de una fuente no fiable; tarda decenas de milisegundos |
| `words` | `Mapping[str, str \| tuple[str, str]]` | `None` | [Palabras propias](#words) y sus modelos |

El objeto guarda la ruta absoluta del diccionario en `path`, de tipo `Path` y solo de lectura. El archivo del diccionario se proyecta en memoria, así que los procesos con el mismo archivo comparten su memoria. Mientras exista un analizador, el archivo no debe sobrescribirse en su lugar, pero se puede sustituir por un archivo nuevo; en Windows un archivo abierto no se puede ni sustituir ni borrar. Un diccionario es un dato de confianza, como el código: la carga rechaza un archivo dañado, pero no todo archivo creado a propósito, que puede hacer fallar el análisis. Un diccionario de una fuente no fiable se carga con `verify=True`: entonces un archivo creado a propósito se rechaza con `ValueError`, y pickle conserva la comprobación.

## Métodos

<div class="metric-card" markdown>

### Análisis de una forma de palabra { #analyze }

`analyze` · `list[Analysis]`
{ .metric-meta }

``` {.python .signature}
analyze(word)
```

Los análisis de la forma de palabra, primero el más probable; las probabilidades suman 1. Las mayúsculas no importan para buscar la palabra en el diccionario, aunque un token con mayúscula también puede ser un nombre, y una palabra que no está tal como se escribe se busca sin sus tildes y con una diéresis perdida ([ortografía](analysis.md#spelling)). Un verbo con pronombres enclíticos se analiza como su verbo ([clíticos](analysis.md#clitics)), un token que el diccionario no tiene - un signo, un número, un nombre - [por reglas](analysis.md#rules), y una palabra desconocida en minúsculas se [adivina](analysis.md#guess). Un token que nada analiza - con un espacio o un carácter de control, una palabra en minúsculas sin palabras del diccionario con su terminación como `qzxw` - no tiene análisis. El modelo de palabras desconocidas se lee con la primera palabra adivinada, en un milisegundo y medio.

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `word` | `str` | - | Forma de palabra |

Excepciones:

- `TypeError` - una palabra que no es una cadena.

=== "Código"

    ``` python
    [(a.lemma, a.pos, round(a.prob, 3)) for a in morph.analyze("casa")]
    [(a.lemma, a.source) for a in morph.analyze("zumbeábamos")][:1]
    ```

=== "Resultado"

    ```
    [('casa', 'NOUN', 0.986), ('casar', 'VERB', 0.013), ('casar', 'VERB', 0.0)]
    [('zumbear', 'guess')]
    ```

</div>

<div class="metric-card" markdown>

### Análisis de una lista de formas { #analyze_many }

`analyze_many` · `list[list[Analysis]]`
{ .metric-meta }

``` {.python .signature}
analyze_many(words)
```

Los análisis de cada forma de palabra, como con [`analyze`](#analyze).

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `words` | `Iterable[str]` | - | Formas de palabra: una lista, una tupla, un generador |

Excepciones:

- `TypeError` - una cadena o bytes en lugar de una colección de palabras, una palabra que no es una cadena.

=== "Código"

    ``` python
    [len(analyses) for analyses in morph.analyze_many(["el", "gato", "come"])]
    ```

=== "Resultado"

    ```
    [2, 1, 2]
    ```

</div>

<div class="metric-card" markdown>

### Análisis de una oración en contexto { #analyze_sentence }

`analyze_sentence` · `list[list[Analysis]]`
{ .metric-meta }

``` {.python .signature}
analyze_sentence(words)
```

Los análisis de los tokens de una oración, tal como los da [`analyze`](#analyze), ordenados por el modelo de contexto del diccionario: el primero es el que el modelo eligió por los tokens de alrededor, y `prob` es su puntuación en esta oración. Unas pocas reglas del español ponen después primero otro análisis donde solo él cabe, y las puntuaciones del modelo se conservan:

- un artículo ante un verbo en forma personal es el pronombre clítico (`no la descubras`), y también uno tras otro clítico (`se la mira`) y `la` o `lo` ante un sustantivo en plural que puede ser un verbo en forma personal (`no me la quites`, `¿me lo preguntas?`), aunque no tras una preposición o un determinante ni ante una palabra cuyas formas personales son imperativos, y tras una preposición `la`, `las` y `los` son el artículo (`de la luthiere`);
- un sustantivo justo tras un verbo que rige un infinitivo sin preposición es ese infinitivo (`puede ser`, `parecía pesar`), pero no tras otro verbo (`perdió poder`);
- `pesar` de `a pesar de` es el infinitivo, como en los treebanks, mientras que el sustantivo se mantiene en otros casos (`con profundo pesar`), y también `decir` de `es decir`, como en GSD, PUD y COSER;
- `poder` y `deber` son auxiliares cuando en su cláusula sigue un infinitivo y verbos plenos en otro caso (`¿cómo podrán los ciudadanos creer?`, también ante un infinitivo que perdió su `-r` y se lee como imperativo: `no puedo llevalos`; pero `puede que llueva`, `debo dinero`), `querer` y `saber` son verbos plenos, como en los treebanks, salvo una forma no personal de ellos ante un infinitivo (`¿quieres un café?`, `sabe nadar`, pero `sin saber defender`);
- un clítico de primera o segunda persona ante un verbo es dativo cuando el verbo tiene otro complemento (`me lo dio`, `me dio el libro`, `me dijo que`, `te agradezco lo que haces`; `usted` en `me mira usted` es el sujeto), tras `se` (`se nos complicó`) y con un verbo que rige un dativo de la persona, como `gustar`, `parecer`, `decir` o `dar` (`me parece bien`), y acusativo en otro caso (`me miró`, `te quiero mucho`); el verbo de un clítico que subió desde un infinitivo es el infinitivo (`te quiero ayudar`, `te vengo a buscar`, pero `te quiero decir algo`); y no es reflexivo cuando no concuerda con el verbo en forma personal (`te quiero`); `se` ante `lo`, `la`, `los` o `las` es el dativo (`se lo di`);
- una forma de `ser` e `ir` es `ir`:
    - tras un clítico reflexivo, salvo que siga un predicado, y ante `de` si el clítico concuerda con la forma (`se fue`, `se fue de casa`, pero `me fue muy difícil`, `me fue de gran ayuda`);
    - ante `a` (`á` en la escritura antigua) y su destino, salvo que siga una locución prepositiva o adverbial, una hora o `al` con un infinitivo (`fue a casa`, pero `fue a partir de 1990`, `fue al principio`, `fue a las cinco`, `fue al ver`);
    - ante un gerundio (`fue cayendo`);
    - no cuando el modelo lee el adverbio `fuera` tras un verbo, una preposición o un adverbio (`echó fuera a los intrusos`);
- `que` tras una coma en una cláusula con `tan` y un adjetivo o un adverbio, o justo tras `tanto` y un sustantivo, es la conjunción de la consecuencia (`tan cierto es eso, que`, `con tanta premura, que`, pero no `tan solo cinco países, que`), y `basta` sola en su oración, también con `ya`, es el verbo `bastar` (`¡Basta!`);
- una palabra tras un clítico, la negación, `tú` o `yo` es un verbo (`que te vayas`, `no vayas`, `yo bebo`), aunque no tras una preposición (`punto de no retorno`), ni un nombre con mayúscula tras `no` (`y no Lima`), ni tras un `tú` o un `yo` que sigue a un verbo (`¿has visto tú cosa igual?`), y también un sustantivo tras `mientras`, `quien` o `quienes`, incluso tras una preposición (`mientras anda`, `a quien amas`); tras un clítico también lo es un adverbio, un adjetivo o un participio (`se acerca`, `te quedas`, `me visto`), y tras `le`, `les`, `la` y `lo`, un sustantivo en plural que puede ser un verbo (`le faltas`), y tras un artículo un sustantivo que el artículo no puede llevar y que puede ser un verbo: `lo` no lleva sustantivo, `la` no lleva uno masculino, `las` y `los` no llevan uno del otro género ni en singular si los recuentos lo leen como verbo o es un sustantivo del otro género en singular (`lo mato`, `yo la amo`, `las pienso`, `así las uso`, pero `lo presente`, `las colores`); tras un clítico, `mientras` y `quien` el verbo no es un imperativo (`se la mira`, `mientras papá` sigue siendo un sustantivo);
- un sustantivo que los recuentos leen ante todo como un verbo en forma personal es ese verbo, salvo que lo preceda un determinante, un numeral, una preposición, un verbo, un adverbio de cantidad o un adjetivo que concuerda con él, que esté coordinado con un sustantivo que los recuentos no leen como verbo o que lo siga un complemento con `de` (`pero escucha`, `cierro los ojos`, `la cosa anda mal`, `¿qué buscas?`, pero no `la escucha`, `más gana`, `como muestra de buena voluntad`); `qué` que el modelo lee como determinante ante un verbo en forma personal es el pronombre si los recuentos leen esa palabra como verbo o no es un sustantivo (`¿qué buscas?`, pero no `¡qué pregunta!`); un sustantivo tras un verbo en forma personal e `y`, `e`, `o` u `u` es un verbo de la misma persona y número (`atormenta y angustia`), y también un sustantivo tras un sustantivo del otro género, al que no puede seguir en un sintagma nominal, si puede ser un verbo de ese sujeto y en su cláusula no hay otro verbo en forma personal (`mi vecino ladra`, donde `vecino` es entonces un sustantivo), aunque un adjetivo del modelo solo encabeza un sujeto tras un determinante (`llamado rastra` se mantiene);
- una palabra justo tras una forma de `haber` que no sea `hay` y que el modelo lee como sustantivo o adjetivo es el participio de un tiempo compuesto, y `haber` ante él, el auxiliar (`habrá costado`, `hubiera estado`, pero `hay partido`);
- una abreviatura con mayúscula de dos letras o más que el modelo lee como nombre es el pronombre del diccionario (`Ud.`, `Vd.`), y la abreviatura de un título, con un nombre detrás o sin él, también en minúsculas, es el sustantivo del título con su lema completo (`el Sr. García`, `el Sr. de Santorcaz` y `los Sres.` son `señor`, `la Dra. López` es `doctora`, `Dª María` es `doña`, pero `Cap. II` y `el Ing. González` se quedan), mientras que una abreviatura de una letra es una inicial (`P. Pérez`), y también `V.` tras una inicial, no `usted` (`J. V. Foix`);
- un imperativo con mayúscula que abre una oración no es un nombre (`Indique si desea`), salvo que el modelo ponga por encima un sustantivo del diccionario (`Sangre de Abel`), tampoco lo es un verbo de `tú` tras `¿` o `¡` ante una palabra en minúsculas (`¿Quieres más?`, `¡Eres un ingrato!`), ni un verbo con clíticos que abre una oración y que el diccionario no tiene como palabra, salvo que siga un verbo en forma personal, también tras `no` y clíticos (`Dime, ¿no te parece?`, pero `Mandela dijo`, `Lucila se había puesto`), ni una palabra que abre una oración y que los recuentos leen como verbo en forma personal o es un diminutivo del diccionario sin nombre propio igual, salvo que siga una palabra con mayúscula que no sea abreviatura o un verbo en forma personal (`Anda.`, `Escucha, Inés`, `Abuelita, ven`, pero `Pere Esteve`, `Minia calló`, `Rosita`); una palabra con mayúscula dentro de una oración a la que los clíticos darían una tilde que no tiene es un nombre (`en Mirandola`); un verbo con clíticos ante `usted` es el imperativo (`perdoneme usted`);
- una palabra del diccionario que suele ser un verbo con clíticos lo es (`¡Cállate!`);
- un verbo raro cede ante uno frecuente con la misma forma, ante un infinitivo también un auxiliar (`aunque vengan` es `venir`, no `vengar`, `no pudimos hablar` es `poder`), salvo que el modelo haya elegido un participio (`había entrevisto`), y ninguna forma de `tú` sigue a `se` (`se viste` es `vestir`).

El modelo y las reglas leen una grafía antigua o coloquial como la palabra que representa: `fué` como `fue`, `podia` como `podía`, `trabajao` como `trabajado`. Una palabra con mayúscula conserva su grafía, como un nombre (`Ramon`), salvo que abra la oración y el diccionario la lea como palabra antes que como nombre (`Fué`). Una oración en mayúsculas se lee como se escribiría en minúsculas: en `EL MINISTRO HABLÓ` la palabra del diccionario `MINISTRO` no es un nombre por sus mayúsculas, mientras que un nombre del diccionario (`MADRID`), una sigla del diccionario (`EL IVA`), una palabra que los treebanks solo tienen como nombre (`LA OTAN`, no `otar`), una palabra que el diccionario no tiene y una sigla que el modelo sigue leyendo como nombre siguen siendo nombres. Un título de una palabra y un número romano de una letra también es una oración así: `CAPÍTULO I`.

Los tokens son los de una oración en orden, tal como los toma `analyze`: una contracción (`del`) o un verbo con clíticos (`dámelo`) es un solo token. Una oración de un token se analiza como con `analyze`, y una de más de 256 tokens, por partes de unos 256. El modelo - una pequeña red neuronal entrenada con los treebanks UD Spanish AnCora y GSD - se lee en la primera llamada, en un par de milisegundos; el método libera el GIL.

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `words` | `Iterable[str]` | - | Tokens de la oración: una lista, una tupla, un generador |

Excepciones:

- `TypeError` - una cadena o bytes en lugar de una colección de tokens, un token que no es una cadena;
- `ValueError` - el diccionario no tiene modelo de contexto.

=== "Código"

    ``` python
    sentence = morph.analyze_sentence(["Ella", "la", "vio"])
    [(analyses[0].lemma, analyses[0].pos) for analyses in sentence]
    [analysis.pos for analysis in morph.analyze("la")]
    ```

=== "Resultado"

    ```
    [('él', 'PRON'), ('él', 'PRON'), ('ver', 'VERB')]
    ['DET', 'PRON', 'DET', 'NOUN']
    ```

</div>

<div class="metric-card" markdown>

### Lematización { #lemmatize }

`lemmatize` · `list[str]`
{ .metric-meta }

``` {.python .signature}
lemmatize(words)
```

Los lemas de los análisis más probables de las formas de palabra; un token sin análisis vuelve en minúsculas. Los lemas iguales son un mismo objeto de cadena, así que los lemas de un texto grande ocupan poca memoria; el método libera el GIL.

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `words` | `Iterable[str]` | - | Formas de palabra: una lista, una tupla, un generador |

Excepciones:

- `TypeError` - una cadena o bytes en lugar de una colección de palabras, una palabra que no es una cadena.

=== "Código"

    ``` python
    morph.lemmatize(["Los", "niños", "cantaban", "canciones"])
    ```

=== "Resultado"

    ```
    ['el', 'niño', 'cantar', 'canción']
    ```

</div>

<div class="metric-card" markdown>

### Análisis de un documento { #annotate }

`annotate` · `anyseg.Document`
{ .metric-meta }

``` {.python .signature}
annotate(document, *, context=True)
```

Rellena las columnas `lemma`, `upos` y `feats` de las palabras de un documento del segmentador [anySeg](https://sergeyshk.github.io/anySeg/) con el análisis más probable de cada palabra en el contexto de su oración, en el orden en que [`analyze_sentence`](#analyze_sentence) ordena los análisis de sus tokens, y devuelve el documento; con `context=False`, en el orden de `analyze`, unas siete veces más rápido. Los valores anteriores de estas columnas se sustituyen. Un token que el segmentador deja como una sola palabra y cuyo análisis tiene varias recibe esas palabras: `pónganselo` se convierte en el token multipalabra `pongan` + `se` + `lo`, el imperativo de `poner` y dos pronombres. El método devuelve entonces un documento nuevo con esas palabras, mientras que el dado también se rellena, ese token con el análisis del token entero. Un documento cuyas palabras no pueden cambiar (tiene núcleos, dependencias mejoradas o nodos vacíos) conserva sus palabras, y también un token cuya palabra tiene XPOS o MISC distinto de los espacios tras un token, que otras palabras perderían, como en un documento leído de CoNLL-U; ese token recibe el análisis del token entero. Un número con una unidad queda como una sola palabra, como en los treebanks: `48km`. Las palabras de un token multipalabra se analizan por el token: `dime` dividido en `di` + `me` es el imperativo de `decir` con el pronombre `me`, y los clíticos tras un verbo son pronombres; un clítico de primera o segunda persona toma su caso del verbo y, en contexto, de un complemento tras el token: dativo con un verbo que rige un dativo de la persona (`dime`) o ante un complemento (`devuélvenos el dinero`), reflexivo con un verbo en forma personal con el que concuerda, acusativo con otro verbo en forma personal (`llámame`) y reflexivo con un infinitivo o un gerundio (`dedicarme`). Una palabra sin análisis recibe como lema su forma en minúsculas y la categoría `X`. El método libera el GIL. esMorph no depende de anySeg: el documento es un `anyseg.Document` o un objeto con los mismos `column("form")`, `multiword_tokens` (un token tiene `text` y `words`, una palabra tiene `index`), `sentences` (una oración tiene `words`) y `set_columns`; un objeto sin `sentences` es una sola oración, y con `context=False` no se leen; un objeto sin `with_words` conserva sus palabras.

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `document` | `anyseg.Document` | - | Documento del segmentador (`pip install anyseg`) |
| `context` | `bool` | `True` | Ordenar los análisis con el modelo de contexto |

Excepciones:

- `ValueError` - las palabras de los tokens multipalabra no son palabras consecutivas del documento en orden, las primeras palabras de las oraciones no son palabras del documento en orden, el análisis es en contexto y el diccionario no tiene modelo de contexto;
- `TypeError` - un objeto que no es un documento, una forma o el texto de un token que no es una cadena, un token sin `text` o `words`, una palabra sin `index` o con un índice que no es un entero.

=== "Código"

    ``` python
    from anyseg import Segmenter

    document = morph.annotate(Segmenter("es").segment("Pónganselo ya."))
    [(word.form, word.lemma, word.upos) for word in document.words]
    document = Segmenter("es").segment("Ella la vio.")
    morph.annotate(document, context=False).words[1].upos
    morph.annotate(document).words[1].upos
    ```

=== "Resultado"

    ```
    [('Pongan', 'poner', 'VERB'), ('se', 'él', 'PRON'), ('lo', 'él', 'PRON'), ('ya', 'ya', 'ADV'), ('.', '.', 'PUNCT')]
    'DET'
    'PRON'
    ```

</div>

<div class="metric-card" markdown>

### Forma de palabra del diccionario { #is_known }

`is_known` · `bool`
{ .metric-meta }

``` {.python .signature}
is_known(word)
```

Si el diccionario tiene la forma de palabra, tal como está escrita o como un verbo del diccionario con clíticos; como en `analyze`, las mayúsculas y las tildes perdidas no importan. Los tokens analizados por reglas, las palabras adivinadas, las grafías coloquiales que solo las reglas leen como palabras del diccionario (`trabajao`, [Análisis de palabras](analysis.md#spelling)), una forma personal con un enclítico sin tilde (`quedose`, [Análisis de palabras](analysis.md#clitics)) y una abreviatura sin su punto (`etc`) no están en el diccionario.

| Parámetro | Tipo | Por defecto | Descripción |
| :-------- | :--- | :---------- | :---------- |
| `word` | `str` | - | Forma de palabra |

Excepciones:

- `TypeError` - una palabra que no es una cadena.

=== "Código"

    ``` python
    morph.is_known("Gatos"), morph.is_known("zumbeábamos")
    ```

=== "Resultado"

    ```
    (True, False)
    ```

</div>

## Diccionario { #dictionary }

El diccionario del paquete se crea a partir del [Wiktionary](https://en.wiktionary.org) en inglés de octubre de 2026 con las palabras y las formas que solo tiene el [Wikcionario](https://es.wiktionary.org) en español de noviembre de 2026: 717 mil formas de palabra de 136 mil lexemas. La edición en español aporta sustantivos, adjetivos, adverbios e interjecciones y formas nuevas de las palabras de la inglesa, pero no nombres propios ni verbos nuevos; su sustantivo puede tener la grafía de una forma de un verbo que los treebanks no tienen (`cabriola` de `cabriolar`); su palabra cede ante una grafía coloquial o antigua de una palabra de la edición inglesa (`juera` es `fuera`, `espectativa` es `expectativa`) y ante un verbo con clíticos (`abrázala` es `abraza` + `la`), y con mayúscula es sobre todo un nombre propio (`Navas`). Los símbolos de unidades (`km`, `kg`) vienen de una tabla propia, y los determinantes, los pronombres, las preposiciones, las conjunciones y los numerales en letras, de una tabla según el treebank [UD Spanish AnCora](https://github.com/UniversalDependencies/UD_Spanish-AnCora), cuyas convenciones siguen los lemas y los rasgos ([Análisis de palabras](analysis.md#ud)). Las probabilidades de los análisis vienen de las partes de entrenamiento de UD Spanish AnCora y [UD Spanish GSD](https://github.com/UniversalDependencies/UD_Spanish-GSD); las formas que estas no tienen se ordenan por su terminación y los rasgos más comunes. El diccionario se distribuye bajo la licencia [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).

La propiedad `dictionary_info` describe el diccionario del analizador: la fuente y su instantánea principal con su SHA-256, las instantáneas de todas sus fuentes con las suyas (`snapshots`), la licencia, la versión de Universal Dependencies y los treebanks de las probabilidades con sus licencias, para un diccionario con modelo de contexto la versión y los treebanks de su entrenamiento (`context`), para un diccionario con modelo de [palabras desconocidas](analysis.md#guess) las instantáneas y el número de palabras del diccionario de las que aprendió y las partes de entrenamiento de los treebanks de sus pesos con su SHA-256 (`paradigms`), el número de formas de palabra y la suma de verificación del archivo. Cada acceso devuelve un dict nuevo; su tipo para los verificadores de tipos es `esmorph.DictionaryInfo`, el de `context`, `esmorph.ContextInfo`, y el de `paradigms`, `esmorph.ParadigmsInfo`.

=== "Código"

    ``` python
    info = morph.dictionary_info
    info["source"], info["license"], sorted(info["treebanks"])
    ```

=== "Resultado"

    ```
    ('Wiktionary', 'CC BY-SA 4.0', ['UD_Spanish-AnCora', 'UD_Spanish-GSD'])
    ```

## Palabras propias { #words }

El parámetro `words` añade palabras que el diccionario no tiene. Cada palabra viene con su modelo: una palabra del diccionario en la misma forma, normalmente el lema.

- La palabra toma las formas de los lexemas de su modelo con sus rasgos, su orden y sus proporciones: `{"tiktokear": "bloguear"}` da `tiktokeo`, `tiktokeó` y `tiktokeando`.
- Un modelo con lexemas de varias categorías necesita la categoría, una etiqueta de UD en mayúsculas, en un par: `{"zajo": ("bajo", "NOUN")}`; el par puede ser una lista, y varias categorías se separan con comas: `{"tiktokero": ("bloguero", "ADJ,NOUN")}`. Una categoría vacía es ninguna.
- La palabra toma las terminaciones de su modelo, así que el modelo es una palabra de la misma categoría con la misma terminación: `{"marramiau": ("miau", "INTJ")}`, `{"Wolfsburgo": ("Hamburgo", "PROPN")}`.
- Un modelo puede ser una palabra propia dada antes que la palabra: `{"tiktokear": "bloguear", "feisbuquear": "tiktokear"}`.
- Una palabra propia puede tener letras que el diccionario no tiene.
- Una palabra del diccionario dada como palabra propia conserva sus análisis, y los nuevos se suman a ellos.
- Los análisis de las palabras propias son los de las palabras del diccionario, con `source` igual a `"dictionary"`, y se [flexionan](inflection.md) como sus modelos.

=== "Código"

    ``` python
    own = Analyzer(words={"tiktokear": "bloguear", "zajo": ("bajo", "NOUN")})
    [
        (analysis.lemma, analysis.pos)
        for analysis in (own.analyze(word)[0] for word in ["tiktokeó", "zajos"])
    ]
    ```

=== "Resultado"

    ```
    [('tiktokear', 'VERB'), ('zajo', 'NOUN')]
    ```

Un modelo que no está en el diccionario, un modelo con lexemas de varias categorías sin la categoría, una categoría que el modelo no tiene (`("bajo", "noun")`), una palabra sin la terminación de su modelo (`"tiuteo"` como `"bloguear"`) y una palabra con un espacio lanzan `ValueError`. El analizador comparte el diccionario proyectado en memoria con los analizadores del mismo archivo. Veinte mil palabras propias se añaden en una vigésima a una tercera parte de segundo (los verbos tardan más), y el análisis es unos pocos por ciento más lento. Cada analizador guarda en memoria sus palabras propias: veinte mil palabras de los treebanks ocupan unos 4 MB, veinte mil verbos unos 2 MB. Añadirlas necesita por un momento hasta unos 35 MB más, que el proceso puede conservar para otros usos, así que un proceso con un analizador así crece en 10-40 MB. Pickle conserva las palabras propias, y un proceso que restaura muchas veces un analizador con palabras propias o sus análisis, como lo hace un proceso de un pool, crea el analizador una sola vez y conserva los dos últimos analizadores así creados hasta que termina el proceso. El [comando](cli.md#options) toma las palabras propias de un archivo con `-w`.

## Hilos y procesos { #parallel }

Un mismo analizador se puede usar desde varios hilos. `lemmatize`, `analyze_sentence` y `annotate` liberan el GIL, así que los hilos los aceleran. `analyze_many` crea los análisis como objetos de Python, así que los hilos lo aceleran poco en cualquier Python, también sin GIL (3.14t, 3.15t): para un texto grande, `lemmatize` o los procesos son más rápidos. El analizador y los análisis se serializan con pickle, así que funcionan con `multiprocessing` y joblib: los procesos comparten el diccionario proyectado en memoria. Serializar un análisis cuesta más que encontrarlo, así que los procesos que devuelven lemas o tuplas de campos son más rápidos que los que devuelven análisis. Pickle guarda la ruta absoluta del archivo del diccionario (ninguna para el diccionario del paquete) y el lugar del análisis en las tablas de ese diccionario, que solo se busca de nuevo con otro diccionario: al deserializar, cada diccionario se carga una vez por proceso, así que los análisis deserializados uno a uno comparten un mismo analizador, un análisis cuyo archivo de diccionario ya no existe o es de otra versión del formato toma el diccionario del paquete, y un archivo dañado lanza `ValueError`. Un análisis que el diccionario no tiene, como uno guardado con otra versión del diccionario, conserva sus campos, pero `forms()` da una lista vacía e `inflect` lanza `FormNotFoundError`.

=== "Código"

    ``` python
    from concurrent.futures import ThreadPoolExecutor

    texts = [["los", "niños", "cantaban"], ["el", "gato", "come"]]
    with ThreadPoolExecutor(2) as pool:
        lemmas = list(pool.map(morph.lemmatize, texts))
    lemmas
    ```

=== "Resultado"

    ```
    [['el', 'niño', 'cantar'], ['el', 'gato', 'comer']]
    ```
