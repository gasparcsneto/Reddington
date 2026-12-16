# Catálogo de rascunhos no Studio

Em **Saved drafts**, a biblioteca carrega uma página de metadados
quando o operador abre o painel. Cada entrada mostra o nome e o ID,
a geração, a base, a revisão publicada e o recibo da geração quando
existe. **More drafts** usa o cursor retornado pela API e **Refresh
saved drafts** volta à primeira página. A abertura por ID continua
disponível no mesmo painel.

Ao escolher uma entrada, o Studio lê o rascunho individual e abre
a geração efetivamente recebida. A listagem pode ter mostrado
uma geração anterior. Salvar e publicar continuam a usar as
precondições da geração e da revisão-base no editor. A biblioteca
normal continua a listar revisões publicadas.

Os testes Chromium em 1440×900 e 390×844 cobrem a paginação de 21
rascunhos sintéticos, abertura de uma geração salva depois da
consulta, atualização da lista, visibilidade em smartphone e
remoção do catálogo ao trocar para um perfil sem papel de operador.

[Evidência](evidence/workflow-draft-catalog-studio.json) ·
[Checkpoint](../rades/workflow-draft-catalog-studio-state.json)
