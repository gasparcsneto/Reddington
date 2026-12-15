# ADR 0009 · Retenção de notas por perfil

**Estado** · Proposta com teste de referência SQLite.

O store tem notas de perfil, recibos determinísticos e recibos de
inferência. A exclusão atual da nota remove sua linha e preserva as
cópias históricas em turnos. Registros antigos entram na migração com
o comportamento de retenção atual.

| Alternativa | Consequência |
| --- | --- |
| Retenção padrão por instalação | Um prazo uniforme é fácil de administrar, mas aplicar a política a notas existentes muda o tempo de vida de valores já salvos. |
| Prazo relativo renovado automaticamente | Uma repetição de PUT pode renovar a nota sem nova intenção do titular. |
| Prazo absoluto opcional por nota | Compatível com a gravação atual e repetível com o mesmo instante. A validação usa o UTC do servidor. |

A terceira opção é a referência inicial. A transação SQLite
serializa admissão e remoção. Um turno já admitido conserva
seu instantâneo dentro do prazo operacional. Novos recibos
determinísticos de notas com prazo conservam proveniência, de modo que
a retenção do histórico pode evoluir separadamente. A resposta do
modelo e os recibos anteriores seguem seus contratos de histórico.

O prazo é aplicado no lookup mesmo com coleta pausada. A coleta física
ocorre em lotes curtos. Backup e restauração continuam sujeitos à
política de retenção do ambiente. Primeiro implemente a migração e
as operações do store, depois a API e a interface. A extensão
de memória e o provedor Hermes ACP conservam checkpoints independentes.
[Especificação e aceitação](../phase-1/profile-memory-retention.md)

O schema v10 implementa a referência para leitura, admissão e coleta
em lote. A suíte testa upgrades de v7, v8 e v9 e confirma o contrato
dos recibos no SQLite. O ensaio HTTP confirma a fronteira nas rotas
existentes com um prazo provisionado na fixture.
[Implementação do store](../phase-1/profile-memory-retention-store.md)

O PUT autenticado usa a mesma fronteira de identidade no momento
da gravação de prazo. O processo HTTP agenda um lote na inicialização
e outro a cada minuto. A coleta usa a conexão do store e permanece
independente do modo de worker dos workflows.
[API e coleta](../phase-1/profile-memory-retention-api.md)
