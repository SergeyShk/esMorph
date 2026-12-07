# esMorph

![esMorph](img/esmorph.svg)

**esMorph** es un analizador morfológico del español: un núcleo en Rust con API para Python. Para una forma de palabra el analizador busca sus análisis en un diccionario creado a partir de Wiktionary - el lema, la categoría gramatical y los rasgos de [Universal Dependencies](https://universaldependencies.org/) -, los ordena por probabilidad y construye las formas de la palabra: conjugación, género y número.

!!! note "Versión temprana"
    Hasta la 1.0 la API puede cambiar entre versiones 0.x; los cambios se describen en las notas de cada versión.

## Funciones

<div class="grid cards" markdown>

-   :material-magnify:{ .lg .middle } __Análisis__

    ---

    Lema, categoría y rasgos de UD, probabilidad del análisis; el análisis de una oración en contexto, listas de palabras, lematización y documentos del segmentador anySeg sin el GIL; palabras propias por una palabra modelo

    [:octicons-arrow-right-24: Analizador](analyzer.md)

-   :material-tag-text-outline:{ .lg .middle } __Universal Dependencies__

    ---

    Categorías, rasgos y lemas según las directrices de UD y las convenciones de AnCora; verbos con clíticos, números, signos y nombres por reglas, grafías coloquiales por la palabra estándar, palabras desconocidas por su terminación

    [:octicons-arrow-right-24: Análisis de palabras](analysis.md)

-   :material-format-letter-case:{ .lg .middle } __Flexión__

    ---

    Formas del lexema y la forma según rasgos de UD: conjugación, género y número

    [:octicons-arrow-right-24: Flexión](inflection.md)

-   :material-console:{ .lg .middle } __Línea de comandos__

    ---

    El comando `esmorph`: lemas, CoNLL-U, TSV o JSON Lines de archivos de texto, tokens o CoNLL-U

    [:octicons-arrow-right-24: El comando esmorph](cli.md)

-   :material-speedometer:{ .lg .middle } __Comparación__

    ---

    Precisión, flexión y velocidad frente a simplemma, spaCy, Stanza, ablaut y verbecc, carga y memoria

    [:octicons-arrow-right-24: Comparación](comparison.md)

-   :material-graph-outline:{ .lg .middle } __Modelos__

    ---

    El modelo de contexto que elige el análisis según la oración y el modelo de paradigmas que adivina las palabras desconocidas

    [:octicons-arrow-right-24: Modelos](models.md)

-   :material-alert-circle-outline:{ .lg .middle } __Excepciones__

    ---

    Excepciones integradas de Python y `FormNotFoundError` para las formas que faltan

    [:octicons-arrow-right-24: Excepciones](exceptions.md)

</div>

## Cómo funciona

El diccionario da todos los análisis de cada palabra con su frecuencia, y un pequeño modelo de contexto elige el análisis por las palabras vecinas; una palabra desconocida se adivina con otro pequeño modelo ([Modelos](models.md)):

![Los análisis del diccionario para «Ella vino ayer.» y la elección del modelo de contexto](img/pipeline.es.svg)

## Instalación

Se requiere Python 3.11 o superior.

``` bash
pip install esmorph
```

Los paquetes precompilados, la compilación desde el código fuente y el crate de Rust se describen en la página de [instalación](installation.md).

## Inicio rápido

=== "Código"

    ``` python
    from esmorph import Analyzer

    morph = Analyzer()
    morph.lemmatize(["Los", "niños", "cantaban", "canciones"])
    [(a.lemma, a.pos, round(a.prob, 3)) for a in morph.analyze("casa")][:2]
    morph.analyze("gatos")[0].inflect(Gender="Fem")
    morph.analyze("hablar")[0].inflect(Tense="Past", Person="3", Number="Plur")
    ```

=== "Resultado"

    ```
    ['el', 'niño', 'cantar', 'canción']
    [('casa', 'NOUN', 0.986), ('casar', 'VERB', 0.013)]
    'gatas'
    'hablaron'
    ```

??? note "Estructura del proyecto"

    *   **crates/esmorph** - el núcleo del analizador en Rust: formato del diccionario, construcción, análisis, reglas, adivinación y flexión
    *   **crates/esmorph-build** - la construcción del diccionario a partir de la exportación de Wiktionary y los recuentos de los treebanks
    *   **crates/esmorph-dict-es** - el crate con el diccionario para `esmorph` en crates.io
    *   **crates/esmorph-py** - el módulo de Python `esmorph._esmorph` sobre PyO3
    *   **python/esmorph** - el paquete de Python
    *   **scripts** - la exportación de Wiktionary y de los recuentos de los treebanks, las convenciones del diccionario, el entrenamiento del modelo de contexto y del modelo de palabras desconocidas, la comprobación del paquete instalado antes de publicar y la comparación con otras herramientas
    *   **data** - las tablas de clases cerradas según UD Spanish AnCora, de los símbolos de unidades, de las grafías coloquiales y de las abreviaturas conocidas, los pesos del modelo de contexto y del modelo de palabras desconocidas
    *   **docs** - documentación de MkDocs en inglés y español
    *   **tests** - pruebas del paquete de Python
