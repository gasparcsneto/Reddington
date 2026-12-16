# API de comparação de rascunho e revisão

`GET /api/workflows/{id}/draft/{generation}/comparison/{revision}`
exige sessão de operador. Os seletores explicitam o workflow, a
geração salva e a revisão publicada. `after` e `limit` controlam as
páginas pelo parser de paginação já usado pelo servidor.

A resposta inclui as referências da comparação, uma página de
mudanças e `next_after`. Cada página consulta o mesmo par. Uma
geração alterada retorna 409. Uma revisão inexistente para o
workflow retorna 404. O resumo inclui apenas os metadados previstos
pelo contrato do store, como IDs, tipos de conexão e nomes de
campos alterados.

O teste HTTP cobre autorização, limite de página, cursor inválido,
comparação de uma revisão antiga após uma publicação concorrente,
recusa após troca de geração e sessão revogada. A apresentação
do resumo no editor é o próximo incremento.

[Evidência](evidence/workflow-revision-comparison-api.json) ·
[Checkpoint](../rades/workflow-revision-comparison-api-state.json)
