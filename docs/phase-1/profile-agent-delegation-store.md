# Armazenamento durável de delegações

A Continuidade 058 acrescenta o schema SQLite v15. As novas tabelas
separam recibos, argumentos ou resultados e eventos sanitizados. O
registro referencia um turno local concluído. A migração preserva os
turnos, notas, índices e recibos preexistentes.
[Migração](../../src/sqlite.rs) · [Armazenamento](../../src/delegation.rs)

## Autoridade e execução

O chamador constrói o escopo a partir de um login autenticado de perfil.
O banco confronta o digest do turno pai com o login original e guarda
um segundo digest com domínio próprio para a delegação. O chamador
fornece os logins que ainda estão vivos e autorizados sempre que
admite, consulta, reserva ou conclui uma tarefa.

O SQLite vincula o pedido aprovado ao manifesto da ferramenta e ao
argumento canônico. A seleção é restrita às duas ferramentas puras do
registro interno com permissão `local:pure` e manifesto v1. A reserva
verifica o conteúdo antes de entregar o argumento ao executor do
próximo lote. A leitura e os eventos permanecem vinculados à
autorização original.

Uma transação `IMMEDIATE` controla admissão e concorrência. Índices
parciais garantem uma tarefa ativa por perfil e uma reserva ativa no
banco. A segunda tentativa recebe outra geração. A conclusão que
chega após cancelamento, revogação, troca do manifesto ou prazo é
recusada. Falha transitória e reserva abandonada podem voltar à fila
com espera de 250 ms, mantendo o prazo absoluto de 30 segundos e o
máximo de duas tentativas. O estado e o evento correspondente são
confirmados na mesma transação.

## Retenção e cópias gerenciadas

Ao terminar, o store remove o argumento e mantém o resultado confirmado
por até cinco minutos ou até perder a autorização. A leitura esconde
o resultado vencido antes do expurgo em lotes. Recibos concluídos e
eventos expiram após 24 horas. Reiniciar o proprietário das sessões
requer reconciliar delegações ativas como interrompidas. Abrir outra
conexão de worker preserva as reservas em andamento.

O backup temporário retira argumentos e resultados, registra as
interrupções e verifica ausência de tarefas ativas. Se a cópia tinha
payload, ela é compactada antes da publicação. O banco ativo mantém
seus dados. O teste verifica a ausência de marcadores sintéticos nos
bytes publicados, além da integridade lógica da cópia.
[Backup](../../src/backup.rs)

Sete testes de integração cobrem a migração, o vínculo ao login original,
idempotência, concorrência, limites, resultado inválido, expiração,
invalidação de argumento ou catálogo, reinício e backup. O próximo
lote liga a autoridade das sessões e o executor de tarefas puras ao
armazenamento. Os testes deste lote aplicam resultados sintéticos
diretamente ao store.
[Testes](../../tests/durable/delegation.rs) ·
[Evidência](evidence/profile-agent-delegation-store.json) ·
[Checkpoint](../rades/profile-agent-delegation-store-state.json)
