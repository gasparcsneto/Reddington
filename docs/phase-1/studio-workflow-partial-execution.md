# Execução até um nó no Studio

O operador seleciona um nó de uma revisão salva e usa
**Run to selected node**. A execução parcial usa o JSON atual
de entrada e a revisão exibida. O botão fica desativado enquanto
há alterações de grafo ou configuração para salvar.
[API e fila](workflow-partial-execution-engine.md)

O painel de resultado mostra o destino, a revisão executada, o
estado do destino e a lista de nós do recorte. A interface
distingue os nós fora do recorte quando o editor mostra a
mesma revisão. Se uma condição descartar o destino, o painel
apresenta o estado descartado e o histórico conserva o escopo.

**Replay partial run** repete o escopo e a revisão fixados.
**Run workflow** executa a publicação completa. O histórico
identifica os runs parciais pelo nó de destino.

## Aceitação

O Chromium testou desktop e smartphone, com navegabilidade por
teclado. O teste local verificou destino descartado e bem-sucedido,
nós fora do recorte, entrada decimal, replay, execução completa,
revisão a salvar e isolamento de perfil. A API em Rust confirma o
escopo exibido em cada etapa.
[Evidência](evidence/studio-workflow-partial-execution.json)
