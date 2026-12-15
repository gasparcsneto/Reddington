# Busca semântica de memória no Studio

A Continuidade 056 acrescenta a escolha de modalidade ao painel
**Profile memory**. **Literal text** é o padrão e mantém a paginação.
**Semantic similarity** fica disponível na sessão do próprio perfil,
usa a busca semântica autenticada e apresenta uma página ordenada por
similaridade. A conta operadora mantém a busca literal com seleção de
perfil. O modo legado mantém a abertura direta por chave.
[HTML](../../web/index.html) · [Comportamento](../../web/editor.js)

Os resultados mostram chave e datas. O valor só é solicitado quando a
pessoa abre uma nota. A cobertura parcial é anunciada no estado da
busca, mesmo quando há resultados. Se o modelo estiver indisponível, o
Studio oferece a troca explícita para **Literal text** no próprio estado
da consulta. O erro não dispara outra modalidade automaticamente.
[API](profile-memory-semantic-api.md)

Trocar a modalidade, editar a consulta ou sair do perfil invalida a
lista pendente. O Studio só aplica a resposta da busca ativa. Um erro de
sessão de uma requisição já cancelada não recarrega a tela. Teclado,
foco do primeiro resultado e anúncio de estado continuam no fluxo de
consulta. Os controles da busca aceitam toque em largura móvel.

## Validação

Chromium foi executado em 1.440 × 900 e 390 × 844. A verificação com o
Qwen local cobriu escolha pelo teclado, abertura explícita da nota,
índice parcial, resultado semântico entregue após troca para literal e
erro 401 antigo entregue após troca para semântica. O 401 foi inserido
pelo ensaio em uma resposta literal já recebida para reproduzir a
corrida de forma determinística. A indisponibilidade e a paginação
literal foram testadas em execuções separadas.
[Teste Chromium](../../tests/studio_memory_semantic_smoke.py) ·
[Evidência](evidence/studio-memory-semantic-search.json)

O próximo lote especifica delegação supervisionada no próprio perfil,
com limites e autorização explícita. A qualificação da cápsula Hermes
segue condicionada a um cgroup delegado e gravável.
[Checkpoint](../rades/studio-memory-semantic-search-state.json)
