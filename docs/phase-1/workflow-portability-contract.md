# Contrato de importação e exportação de workflows

O formato `reddington.workflow-bundle` v1 transporta uma
publicação raiz e o conjunto fechado de publicações filhas
fixadas. O pacote usa UTF-8 e JSON. O primeiro recorte cobre as
publicações puras IR v1 e v3 a v7. As referências filhas de uma
chamada IR v7 seguem a elegibilidade de IR v5 a v7.
[ADR 0025](../decisions/0025-portable-workflow-bundles.md) ·
[Subworkflows e revisões fixadas](subworkflow-contract.md)

## Documento e evidência de conteúdo

O envelope contém `format`, `version`, `root` e `documents`.
A raiz é um par `id`, `revision`. Cada entrada repete esse par
e inclui o documento de publicação como texto JSON em `json`
e o seu SHA-256 hexadecimal em `sha256`. O digest usa os
bytes UTF-8 exatos do texto. A exportação ordena as entradas
por ID ASCII e número de revisão. A mesma seleção de publicações
gera os mesmos bytes no exportador.

O pacote contém dados de configuração publicados. Ele usa
as referências internas do próprio pacote e a sessão de operador.
Execuções, credenciais, sessões, agendas e registros de webhook
ficam em seus stores. Strings e valores literais do documento
fazem parte da configuração portátil. A validação processa o
artefato localmente e só resolve dependências contidas no pacote.

O limite inicial é de 2 MiB por envelope, 512 KiB por publicação,
dezesseis publicações e 96 níveis de JSON. Esses limites mantêm
previsível o trabalho de validação e são separados dos limites
do grafo. O parser rejeita duplicatas de chaves e de publicações,
números fora da representação suportada, bytes inválidos,
formatos desconhecidos, dependências ausentes ou extras e ciclos.
Também confere referências, formas de nós, portas e versões de IR.
[Modelo executável](../../tests/test_workflow_portability_contract.py)

## Prévia e publicação

Um operador fornece o pacote e um namespace de destino de até
32 caracteres do alfabeto de IDs do projeto. A prévia consulta
publicações e recibos em um snapshot de leitura. Ela apresenta
o SHA-256 do envelope, a raiz de destino e um mapa de pares
originais para IDs de destino. Cada destino usa um ordinal na
ordem das publicações e recebe revisão local 1. Por exemplo,
`teste-01` e `teste-02` podem representar duas revisões da mesma
publicação de origem. Cada chamada aponta para o ID de destino
correspondente à sua revisão fixada.

A etapa de aplicação recebe a confirmação explícita desse plano
e recalcula o conteúdo e os conflitos sob transação de escrita.
Ela preserva tipos e tokens numéricos, ajustando IDs e as
referências de publicação conforme o mapa. Publicações novas e
recibo gravam em um único commit. Colisões com uma publicação
existente encerram a operação. Repetir o mesmo envelope no
mesmo namespace reusa o recibo e as revisões fixadas.
Um pacote distinto exige um destino distinto.

A aplicação cria publicações. A admissão de runs, o registro de
gatilhos e outras autorizações seguem suas próprias entradas.
Uma falha antes do commit reverte publicações e recibo. Reabrir
o store permite repetir a confirmação reaproveitando o estado
confirmado. Duas confirmações concorrentes do mesmo plano
resultam em uma gravação e uma resposta idempotente.
[Fila e isolamento](../decisions/0004-runtime-contracts.md)

## Verificação

O modelo SQLite verificou um grafo de dez nós e nove conexões,
o fechamento de dependências com duas revisões do mesmo alvo,
os tokens numéricos, as versões introduzidas pelos incrementos
anteriores, limites de entrada, duplicatas, corrupção, mudanças
após prévia, autorização, concorrência, rollback e reabertura.
A próxima etapa integra validação, prévia e publicação ao runtime
Rust e à API autenticada.
[Evidência](evidence/workflow-portability-contract.json)

N8-029 registra que a Continuidade 002 testou a importação e
exportação no n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. O arquivo observado
continha os dez nós e nove conexões previstos. O envelope e a
remapeamento de referências deste contrato são do Reddington.
[Auditoria experimental](../../audit/n8n/continuity-002/README.md) ·
[Matriz N8-029](../../audit/feature-parity/matrix.csv)
