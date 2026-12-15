# Kanban por perfil no Studio

O Studio apresenta um painel de quadros para o perfil
autenticado. Cada quadro mostra as colunas `To do`,
`In progress`, `Done` e `Cancelled`. Em telas estreitas,
as colunas são empilhadas. A lista de quadros e o histórico
avançam em páginas de dez itens.

1. Crie um quadro por chave e título. Use **New card** para
   criar um cartão em **To do**.
2. Abra um cartão e selecione um pré-requisito do quadro.
   Cartões com dependências pendentes mostram **Blocked**.
   A seção **Prerequisites** apresenta estado e título
   de cada vínculo.
3. Use os botões para iniciar e pausar. Conclusão e
   cancelamento passam por revisão e confirmação na
   revisão exibida.
4. Abra **Board history** para consultar as revisões
   registradas. As transições e os vínculos são operações
   manuais do quadro.

O Studio usa a revisão exibida em cada comando. Um conflito
recarrega o quadro e pede nova revisão ao usuário. O cliente
também apresenta a recusa de ciclo do servidor. Um erro
que deixa a gravação incerta exige atualizar o quadro antes
de outra edição.

Ao mudar de quadro, a seleção, o editor e a confirmação do
cartão anterior são descartados. Ao sair da conta, o painel
limpa dados do perfil e aborta as consultas locais. A troca
de sessão impede que uma resposta atrasada apareça no
painel. O servidor revalida a autoridade em cada operação.

## Evidência

O teste Chromium usa Rust e SQLite reais em loopback, com
viewports de 1440 × 900 e 390 × 844. Exercita navegação por
teclado, página de quadros, criação, prontidão, recusa de
ciclo, alteração concorrente, confirmação terminal,
histórico e resposta atrasada durante logout.

O próximo incremento define rotinas persistentes por
perfil, com escopo, relógio e tratamento explícito de
ocorrências perdidas.
[API](profile-kanban-api.md) ·
[Smoke do Studio](../../tests/studio_profile_kanban_smoke.py) ·
[Evidência](evidence/studio-profile-kanban.json) ·
[Checkpoint](../rades/studio-profile-kanban-state.json)
