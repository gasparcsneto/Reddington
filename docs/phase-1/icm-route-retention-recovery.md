# Retenção e retomada da rota ICM

O teste grava uma nota sintética com expiração no armazenamento existente.
Uma rota seleciona a nota enquanto ela está vigente. O turno persistido
registra sua chave, data de atualização e data de expiração. O conteúdo
do anexo é enviado ao provedor guardado no turno e não é copiado para
o campo de proveniência.

Após o vencimento e reinício do serviço, a nota deixa de ser recuperável.
Um novo turno que exige a nota recebe 404, sem contato adicional com o
provedor. A mesma chave do turno antigo ainda confirma o recibo existente
para o perfil que o criou. A leitura de recibo preserva a política de
histórico do modelo e o isolamento entre perfis.

O teste roda com servidor Reddington, SQLite e guard reais e com provedor
simulado em loopback. Esta etapa qualifica retenção de anexos na admissão.
A política vigente do produto para a saída gerada permanece associada ao
histórico do turno, cuja retenção é uma decisão distinta.

[Evidência](evidence/icm-route-retention-recovery.json) ·
[Checkpoint](../rades/icm-route-retention-recovery-state.json)
