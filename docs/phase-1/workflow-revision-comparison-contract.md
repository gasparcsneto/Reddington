# Comparação de rascunho e revisão publicada

O operador escolhe um workflow, a geração de rascunho e uma revisão
publicada explícita do mesmo workflow. A comparação é somente de
leitura e não usa a revisão pública corrente como substituta de
uma revisão informada. Toda página confirma a geração pedida. Se
o rascunho foi alterado, a consulta retorna conflito em vez de
misturar registros de gerações diferentes.

## Identidades e informação retornada

A proposta organiza os registros em metadados do workflow, nós e
conexões. Uma mudança de nome ou versão de IR identifica o campo
alterado. Nós são classificados como adicionados, removidos ou
alterados pelo ID. Em nó alterado, a saída inclui os nomes dos
campos estruturais modificados, como `kind`, `fields` e
`position`. Os valores de configuração permanecem no documento
de origem. A comparação exige IDs de nó distintos no rascunho,
inclusive quando seu grafo está incompleto.

A identidade de uma conexão registra origem, tipo de saída
por porta ou por rota nomeada, porta ou rota, destino e porta de entrada.
A conexão antiga com porta principal omitida usa `main`. Uma
rota nomeada permanece distinta de uma porta com o mesmo
nome. Ocorrências duplicadas de uma conexão são contadas. A
comparação ignora a ordem de chaves de objetos e preserva a ordem
de listas de configuração, incluindo regras de Switch. A comparação usa os literais numéricos do JSON persistido. Uma
alteração de `1` para `1.0` aparece no campo modificado. A
serialização de entrada pode normalizar formas equivalentes antes
da persistência.

## Escopo, limites e navegação

A consulta usa a sessão de operador e lê o par em um snapshot do
SQLite. A resposta inclui as referências de origem e registros
limitados a 20 por padrão e 50 no máximo. Um cursor numérico
identifica a posição na ordem determinística de categoria, ID e
conexão dentro desse par. Cada página repete workflow, revisão e
geração. A leitura mantém os limites de documentos existentes e
omite do resumo os valores de payloads, de credenciais e de
configuração de ferramentas.

O modelo de referência usa documentos sintéticos e SQLite. Ele
verifica ordem determinística, distinção de números e portas,
conflito de geração, autorização, paginação e ausência de cópia
dos valores do documento. A implementação do operador e a
apresentação no Studio serão qualificadas nas próximas etapas.

[Evidência](evidence/workflow-revision-comparison-contract.json) ·
[Checkpoint](../rades/workflow-revision-comparison-contract-state.json)
