# Contrato de retenção de execuções

O primeiro incremento reduz os dados detalhados de execuções
terminais independentes. Cada workflow começa com retenção
desativada. Um operador autenticado pode configurar um prazo
positivo e aplicar um lote após prévia. O relógio do servidor
define quais execuções concluíram antes do corte. A configuração
e a aplicação ficam no escopo do ID do workflow.
[ADR 0026](../decisions/0026-workflow-run-retention.md)

## Execuções elegíveis

Uma candidata tem estado `succeeded`, `dead_letter` ou
`cancelled` e término estritamente anterior ao corte. Ela
conserva sua publicação fixada. O lote inicial mantém os detalhes
de execuções nas seguintes situações:

- Execução admitida com chave de idempotência, por agenda ou por
  webhook. Os recibos de admissão continuam válidos.
- Origem ou destino de replay, membro ou raiz de subworkflow,
  ou execução vinculada por um evento.
- Execução com efeito externo, aprovação MCP ou publicação de
  IR v2. As trilhas de auditoria seguem o respectivo contrato.

Publicações e configurações de gatilhos permanecem disponíveis.
Os auxiliares internos que não têm efeito externo, como timers,
entradas de join e lotes de batch, são removidos antes dos steps
que referenciam.

## Prévia e confirmação

A política identifica workflow, revisão da regra e idade máxima.
A prévia calcula um corte fixo `agora - idade`, examina até
128 registros ordenados por `(finished_ms, id)` e apresenta até
16 candidatas. O cursor da próxima página mantém o mesmo corte e
avança até o último registro examinado no lote. Registros
protegidos são contabilizados sem copiar seus dados. A prévia
vincula IDs e metadados de elegibilidade a um digest revisável.
O operador pode solicitar outro lote mesmo quando a página
contém apenas registros protegidos. O runtime usa índices para
o cursor e as chaves de proteção, incluindo fontes de replay
e vínculos de evento.

A aplicação usa uma transação SQLite de escrita. Ela verifica a
política, o corte e a elegibilidade de cada ID confirmado. Se um
ID adquiriu vínculo protegido ou sua revisão de política mudou,
a aplicação falha de forma atômica e exige nova prévia.
Execuções alheias que se tornam elegíveis depois da prévia entram
em outro lote. O recibo persistente do digest permite repetir a
confirmação após reinício, sem reaplicar o lote.

## Estado compacto e sequências

O registro compacto mantém ID, workflow, revisão, estado terminal
e datas. O runtime limpa a entrada, os steps e os eventos
detalhados. A API de detalhes, eventos e replay do ID compactado
responde `410 Gone`. O histórico pode mostrar o resumo marcado
como expirado. Novos runs preservam a identidade do ID e as
publicações existentes podem continuar a ser executadas.

Antes de remover eventos antigos, cada lote confirmado grava um
evento de retenção sem payload, com sequência superior à maior
sequência da transação. O evento fica vinculado a um dos registros
compactos e será mantido. Dessa forma um leitor por cursor não
confunde um evento novo com um ID reutilizado pelo SQLite.
A transação reverte tanto a alteração de detalhes quanto o
evento e o recibo em caso de falha. Um backup criado antes da
retenção segue seu próprio prazo e armazenamento.

## Aceitação

O modelo em SQLite temporário testa corte estrito, política
desativada, autorização, cursor em páginas protegidas, dependências
obrigatórias, alteração após prévia, corrida entre replay e
confirmação, confirmação concorrente, rollback e reabertura. Ele
também verifica IDs e cursores após compactar a execução mais
recente e reusar a publicação.
[Evidência](evidence/workflow-run-retention-contract.json)

N8-022 registra histórico visível e estados preservados nos
experimentos do n8n 3.5.6, SHA
`e0804bab8702a0a0313b632e4180f3a3cfff4226`. A rotina de retenção
do n8n consta na documentação. O experimento anterior não cobriu
essa rotina.
[Auditoria](../../audit/n8n/continuity-002/README.md) ·
[Matriz](../../audit/feature-parity/matrix.csv)

## Pontos de integração do runtime

O caminho de replay lê os dados antes de abrir a transação de
admissão na API atual. A implementação da retenção precisa
revalidar a origem dentro dessa transação. A vinculação de
efeitos também verifica a marca de expiração antes de gravar o
vínculo. Se a vinculação gravar primeiro, a confirmação da
retenção reavalia a proteção e recusa o lote. Detalhes e eventos
leem a marca e os dados no mesmo snapshot.
[Admissão e eventos](../../src/sqlite.rs) ·
[Efeitos](../../src/effects.rs)
