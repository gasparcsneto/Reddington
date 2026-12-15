# ADR 0017 · Entrega de rotina na caixa do perfil

**Estado** · Proposta validada em modelo SQLite na Continuidade 074.

A primeira entrega prevista para ocorrências usa a caixa de
entrada do próprio perfil. Uma política declarativa seleciona
ocorrências dentro da tolerância ou inclui recuperações.
Cada concessão recebe uma geração imutável, fixada junto
à ocorrência. O consumidor revalida a geração e a revisão
da agenda antes de gravar o item.

Usar a concessão atual de uma rotina como única autoridade
permitiria publicar pendências que passaram por revogação
e nova concessão. Fixar a geração torna a decisão
reproduzível em reinício e impede essa reativação. A condição
pelo horário da concessão exclui ocorrências antigas
descobertas com atraso.

A caixa e a decisão de publicação compartilham a transação
SQLite. O lote limitado encerra uma entrega por ocorrência
e registra estados silenciosos ou cancelados sem publicação.
O desenho deliberadamente conserva apenas campos de agenda
na caixa. Canais ou efeitos fora desse banco exigem um
contrato próprio de autorização, idempotência e recuperação.
[Contrato e aceitação](../phase-1/profile-routines-delivery-contract.md) ·
[ADR de planejamento da agenda](0016-profile-routines.md)

A Continuidade 075 implementa a captura e a publicação no
SQLite v19. A migração conserva ocorrências da v18 sem criar
entregas retroativas. A cópia de backup conserva a caixa e
revoga concessões ativas com motivo `backup`. Isso dá ao
perfil controle explícito sobre novas publicações após
restaurar um snapshot antigo.
[Store e recuperação](../phase-1/profile-routines-delivery-store.md)

A Continuidade 076 conecta o consumidor ao supervisor de
rotinas. Planejamento e publicação usam lotes e transações
separados na mesma passagem pelos perfis autorizados.
Consultas de leitura evitam adquirir o lock de escrita
quando as filas estão vazias. A falha de publicação
mantém pendências recuperáveis no reinício.
[Supervisor de entrega e testes de processo](../phase-1/profile-routines-delivery-runtime.md)

A Continuidade 077 expõe concessões e a caixa por HTTP
autenticado para o perfil dono da rotina. O comando exige
a geração esperada e o servidor determina o destino único.
A caixa expõe somente os campos do item paginado. O teste
HTTP percorre concessão, publicação por supervisor e
leitura da caixa no processo real.
[API, respostas e validação](../phase-1/profile-routines-delivery-api.md)

A Continuidade 078 mostra a geração, o destino fixo e a
política antes de conceder pelo Studio. A caixa apresenta
histórico paginado por perfil. A revogação e o conflito de
geração preservam a decisão na camada de autorização HTTP.
[Studio e testes de navegador](../phase-1/studio-profile-routine-delivery.md)
