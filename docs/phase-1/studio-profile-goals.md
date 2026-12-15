# Objetivos por perfil no Studio

O painel **Profile goals** fica disponível para membros autenticados
de um perfil. Ao abrir, ele consulta objetivos pela sessão atual.
A lista apresenta título e estado. Selecionar um objetivo carrega
a definição, a revisão e o histórico da mesma projeção devolvida
pela API. Lista e histórico avançam em páginas de dez itens.

1. Abra **New goal** e informe chave, título e critério de conclusão.
2. Ative o objetivo ou pause antes de editar a definição.
3. Para concluir, abra **Review completion** e confira a revisão e
   o critério. **Complete goal** envia a confirmação explícita.
   Cancelamento também tem uma etapa de revisão.
4. Consulte a trilha em **Goal history**. Se outro membro alterar a
   revisão durante a revisão do comando, o Studio carrega o estado
   atualizado e pede uma nova avaliação.

O Studio mantém o painel e as respostas pendentes no escopo do
login. Ao sair, limpa o conteúdo do perfil e encerra suas
consultas locais. Respostas atrasadas são descartadas. A
autorização e a confirmação durável pertencem à API
autenticada. Ativar um objetivo registra seu estado.

## Aceitação

O smoke usa o servidor Rust, SQLite e Chromium em loopback,
com viewports de 1440 × 900 e 390 × 844. O teste usa teclado,
páginas de lista e de histórico, alteração concorrente,
confirmação de conclusão e cancelamento, perfil diferente
e resposta liberada após logout. O próximo incremento
especifica o Kanban por perfil e as dependências entre cartões.
[API](profile-goals-api.md) ·
[Smoke do Studio](../../tests/studio_profile_goals_smoke.py) ·
[Evidência](evidence/studio-profile-goals.json) ·
[Checkpoint](../rades/studio-profile-goals-state.json)
