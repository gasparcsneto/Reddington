# Tratamento durável de falhas terminais

Uma publicação de workflow pode ter um vínculo explícito com uma
publicação pura de tratamento. O operador registra o workflow e a
revisão de origem, o workflow e a revisão de destino e a geração
esperada do vínculo. A troca ou revogação do vínculo invalida
reservas e entregas pendentes da geração anterior. Os dois
workflows têm IDs distintos e são publicações locais.
[ADR 0030](../decisions/0030-durable-workflow-failure-handlers.md)

O primeiro incremento abrange runs manuais integrais de publicações
puras, sem subworkflows ou conectores externos. Execuções parciais,
replays, agendas, webhooks e runs de tratamento ficam fora da
admissão automática. A ordem de execução continua definida pela
fila local. O vínculo não faz parte de um pacote transferível.

## Admissão, falha e entrega

1. A admissão da origem fixa o vínculo ativo e reserva um dos 128
   lugares de tratamento. Uma admissão vinculada sem lugar
   disponível retorna capacidade e não cria execução. A reserva
   conta desde a admissão até a liberação, revogação, expiração
   ou admissão do handler. Uma origem sem vínculo segue o fluxo
   normal da fila.
2. Uma falha transitória preserva a reserva durante as tentativas.
   O cancelamento ou sucesso libera a reserva. Ao gravar a passagem
   da origem a `dead_letter`, a mesma transação registra uma única
   entrega pendente identificada pelo ID do run de origem. O código
   de falha pertence a um catálogo explícito.
3. O supervisor escolhe entregas pendentes em ordem de prioridade
   por data de elegibilidade e ID da origem. Antes de admitir o
   handler, revalida a geração e os pins dentro da transação de
   escrita. O novo run, seu vínculo de proveniência, o estado da
   entrega e o evento ficam juntos no commit.
4. Se a fila de execução estiver cheia, a entrega continua pendente
   e recebe novo prazo com atraso exponencial de 1 segundo até
   60 segundos. Ela expira 24 horas depois da falha terminal. O
   supervisor processa no máximo 32 registros por passagem e
   não usa uma tentativa de execução do handler para adiar uma
   entrega por capacidade.

O evento de entrada do handler tem versão e contém o ID do run,
workflow e revisão da origem, nó que falhou, código de falha e
instante da transição. O conteúdo fica restrito a esses campos.
Mensagens do executor, dados de entrada e saída, stack traces e
credenciais ficam fora do evento. O handler recebe a identidade
própria de execução e o histórico oferece a relação com a origem.

A fila admite no máximo um handler automático por run de origem.
Os leases do worker continuam permitindo novas tentativas do mesmo
run. Um run de tratamento nunca dispara outro handler automático,
mesmo se o workflow dele tiver um vínculo ativo para seus runs manuais.
O replay direto de um handler e o vínculo a efeitos externos ficam
bloqueados no recorte inicial. O replay manual de uma origem é uma
execução explícita à parte e não dispara tratamento automático.

## Recuperação e auditoria

Após reinício, o supervisor lê o mesmo estado, incluindo prazos
de espera. A perda de resposta depois do commit recupera a relação
da origem com o handler já admitido. Revogação concorrente com a
admissão segue a ordem de commits no SQLite. Uma revogação confirmada
antes da admissão invalida a entrega. Quando o handler já foi admitido,
ele permanece consultável e segue o cancelamento operacional normal.
O histórico preserva os vínculos e a retenção protege os registros
relacionados enquanto a entrega ou sua evidência estiverem ativas.

O modelo SQLite usa relógio controlado e dois executores. Ele
verifica falha transitória, falha terminal, cancelamento, saturação
de reservas, atraso e expiração, rollback, recuperação após
reinício, revogação, concorrência e supressão de cascata.

N8-021 registra o erro sintético observado no Canvas e a retentativa
do HTTP Request no laboratório. O Error Trigger tem evidência estática
nas referências fixadas. A entrega durável para um workflow de
tratamento upstream continua sem teste comportamental neste recorte.
[Experimento C2](../../audit/n8n/continuity-002/README.md) ·
[Evidência](evidence/workflow-failure-handler-contract.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
