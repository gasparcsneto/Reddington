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
