# Qualificação do ciclo de revisões

O cenário integra o editor Chromium, a API autenticada, o motor Rust e
o SQLite. Dois operadores e um perfil sintéticos exercitam o mesmo
workflow em 1440 × 900 e 390 × 844.

| Passo | Critério |
| --- | --- |
| Comparar o rascunho com a revisão 1 | O Studio mostra a mudança do nó e mantém o rascunho salvo. |
| Restaurar a revisão 1 | O Studio confirma a origem e gera o rascunho 2. A revisão 2 segue publicada e executável. |
| Comparar o rascunho restaurado | A comparação com a origem informa que o rascunho não tem mudanças. |
| Publicar a geração restaurada | A revisão ativa só avança para 3 após confirmação de publicação. |
| Reiniciar o servidor | O operador recupera o recibo, os runs mantêm as revisões 2 e 3 e o replay parcial mantém a revisão, o plano e a saída da execução original. |
| Validar escopo | Um segundo operador recebe conflito ao reutilizar o recibo alheio. Um perfil recebe `403`. |

O teste integrado usa a seleção por teclado validada no
[PR #125](https://github.com/gasparcsneto/Reddington/pull/125#issuecomment-7758455331).
A regressão da inicialização e as permissões do MCP são verificadas pelos
smokes dedicados. A qualificação cobre a operação local e os dados
sintéticos de teste. Uma instalação multi-host exige critérios próprios.

[Evidência](evidence/workflow-revision-lifecycle-qualification.json) ·
[Checkpoint](../rades/workflow-revision-lifecycle-qualification-state.json)
