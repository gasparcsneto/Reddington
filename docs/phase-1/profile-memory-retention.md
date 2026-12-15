# Retenção de memória persistente por perfil

**Estado** · Contrato proposto no lote C37, sobre o SHA
`d2bdf71ccc4e06595e1e654824f57488b7898e58`. O próximo lote materializa
a migração SQLite e as regras do store. A qualificação do Hermes ACP
em cgroup delegado continua separada da memória local.

## Caminhos atuais

| Caminho | Comportamento no SHA de referência |
| --- | --- |
| `PUT /api/memory/{profile}/{key}` | Escreve ou substitui a nota da chave. O SQLite limita o perfil a 32 notas e o corpo de cada nota a 4.096 bytes. |
| `GET /api/memory/{profile}/{key}` | Retorna chave, valor e `updated_ms` para a nota atual. |
| `DELETE /api/memory/{profile}/{key}` | Remove a linha e retorna `204`. Uma chave inexistente retorna `404`. |
| Turno determinístico | Resolve `recall_key` no `BEGIN IMMEDIATE` que grava o turno. A resposta persistida contém a nota recuperada em `reply.recalled`. |
| Turno local com modelo | Resolve `recall_key` na admissão em SQLite. Entrega o valor ao supervisor em memória e registra chave e horário no recibo. A saída do modelo pode incluir material da nota. |
| Studio e histórico | O editor grava texto por perfil e permite fornecer a chave de recuperação a um turno. O histórico devolve os recibos sob o escopo do perfil. |

No ensaio de referência, um perfil vizinho recebeu `403` ao tentar
excluir a nota. O dono recebeu `204` e o GET continuou retornando
`404` depois de reiniciar o servidor. O recibo determinístico anterior
ainda devolveu a cópia já persistida. Reutilizar a mesma chave de turno
devolveu esse recibo. Uma nova chave de turno chegou sem nota recuperada.
[Ensaio HTTP](evidence/profile-memory-retention-baseline.json) ·
[Store atual](../../src/sqlite.rs) · [Inferência por perfil](profile-inference-context-attachments.md)

## Contrato HTTP e relógio

O `PUT` aceita uma política opcional em objeto discriminado. O campo
ausente conserva a expiração da nota ainda ativa. Em uma chave nova
ou já expirada, a ausência do campo cria uma nota válida até que seja
excluída. `retention: null`, modos desconhecidos e campos adicionais
são pedidos inválidos. O campo novo requer um login de perfil no
próprio escopo ou um login de operador. O caminho legado continua
aceitando o corpo original `{"value":"..."}`.

| Política explícita | Significado |
| --- | --- |
| `{"mode":"until","expires_ms":1800000000000}` em `retention` | Define o instante UTC em milissegundos. O valor deve ser um inteiro, estritamente futuro e a no máximo 365 dias do relógio do servidor no instante da gravação. |
| `{"mode":"until_deleted"}` em `retention` | Retira a expiração do valor gravado, sob a mesma autorização de escrita. |

O instante absoluto torna a validade estável quando o cliente
repete um `PUT` com prazo explícito. Uma repetição que chega depois
do prazo é rejeitada. A aplicação usa o UTC do servidor, obtido uma
vez para a decisão. Na transação de escrita e na admissão de turno,
o instante é lido após obter a reserva SQLite. O store recebe o
relógio como entrada de teste. A precisão continua em milissegundos.

`expires_ms <= now_ms` torna a nota indisponível para GET e para
novas admissões. O efeito de leitura é o mesmo de uma chave ausente.
Um DELETE explícito retorna `204` para uma nota ativa removida e
`404` para chave ausente ou expirada. A exclusão é limitada ao par
`(profile, key)`. Os handlers preservam a decisão de escopo da
identidade atual. A alteração que define ou limpa a política de
retenção revalida o login na barreira de autorização viva.

O GET e o PUT retornam `expires_ms` quando há prazo. O valor ausente
mantém o formato atual e significa válida até exclusão. O Studio
pode mostrar o prazo retornado pelo servidor e reusar o mesmo
instante ao repetir um PUT com prazo explícito. A escolha de
configuração fica no escopo do próprio perfil.
[Autorização atual](../../src/identity.rs)

## Persistência, exclusão e recuperação

A proposta de migração preserva `(profile, key)` como chave primária,
adiciona `expires_ms` anulável e inicializa todas as notas existentes
com prazo ausente. Uma restrição valida o campo SQLite inteiro e
`expires_ms > updated_ms` quando informado. Um índice parcial em
`(expires_ms, profile, key)` auxilia a coleta de notas expiráveis.
A migração é transacional e preserva os recibos existentes.

No PUT, a transação remove as notas vencidas do perfil, resolve a
validade anterior, verifica a capacidade e grava a nota. O limite de
32 notas ativas continua valendo. A mesma transação decide se o PUT
é uma substituição ou usa uma vaga nova. Dois escritores são
serializados pelo SQLite. O último PUT admitido decide o valor.
Recriar uma chave gera uma nota nova no mesmo endereço lógico.
O coletor apaga somente linhas com prazo vencido na transação em
que a exclusão é executada, de modo que uma prorrogação já confirmada
deixa a nota elegível a recuperação.

O processo HTTP executa lotes de até 128 exclusões no startup e em
intervalos de 60 segundos, com ordem por prazo, perfil e chave.
Cada tick faz uma transação curta e registra apenas contagem ou
categoria de erro. Contenção ou indisponibilidade é retomada no tick
seguinte. O filtro de leitura funciona também com o coletor parado.
O PUT recolhe as notas vencidas do perfil mesmo em uma instalação
que usa um worker externo para workflows.

A exclusão cobre a linha do store ativo. SQLite WAL, páginas livres,
backups e recibos podem preservar dados previamente gravados. Uma
restauração recupera o conteúdo do backup sob os filtros e a coleta
de expiração da instalação. Apagamento retroativo de cópias e
retenção de backups exigem política própria. O operador mantém um
relógio UTC válido para a política temporal.
[Backup atual](../../src/backup.rs)

## Admissão e recibos

A admissão em SQLite é o ponto em que um turno passa a usar o
instantâneo da nota. No determinístico, uma nota ausente ou expirada
segue a semântica atual de `recalled: null`. No modelo local, a
referência indisponível retorna `404` antes de criar tentativa ou
chamar o provedor. O instantâneo de uma tentativa já admitida é
imutável até seu prazo operacional, atualmente de 45 segundos.
Depois da admissão, exclusão, vencimento ou substituição afetam as
novas tentativas. A validação do login e o cancelamento continuam
aplicáveis ao envio e à confirmação. A chave de idempotência
identifica o pedido original e devolve o recibo histórico quando
reapresentada sob autorização válida. Uma chave nova resolve a
memória novamente.

Para notas com prazo, o turno determinístico novo conserva apenas
`reply.recalled_source` com chave, atualização e expiração, e
`reply.recalled: null`. A resposta inicial e o replay retornam a
mesma forma sanitizada. Para notas sem prazo, o recibo mantém
`reply.recalled` com o instantâneo, conforme o contrato existente.
O recibo do modelo acrescenta `expires_ms` opcional aos metadados
de `context.memory`. O corpo do contexto continua privado à tentativa.
Os recibos legados permanecem disponíveis com o conteúdo original.
Uma resposta histórica pode mencionar texto já recebido da nota.
Esses recibos pertencem ao histórico do perfil e ficam fora das
fontes de memória ativa.

## Aceitação

| ID | Cenário | Resultado esperado |
| --- | --- | --- |
| MRET-01 | DB v9 e recibos antigos migram e reabrem | Nota existente segue disponível até excluir. Campos e histórico prévios são compatíveis. |
| MRET-02 | Prazo futuro, entrada inválida e leitura exatamente no limite | Instante absoluto verificado, ativa antes do limite, ausente a partir dele. |
| MRET-03 | Dois perfis usam a mesma chave e um tem nota vencida | O outro perfil mantém seu valor e a política de retenção. |
| MRET-04 | Renovação e coleta concorrem em duas conexões | SQLite serializa criação, mudança de prazo, quota e coleta. A eliminação usa o prazo confirmado. |
| MRET-05 | Nota expira após a admissão e o pedido recebe replay | O turno admitido usa seu instantâneo. O replay é histórico. A nova admissão ignora a nota no determinístico e recusa seu uso no modelo. |
| MRET-06 | Remoção, reinício e recibos | A nota deixa o store ativo. Novos recibos de nota com prazo conservam metadados. Recibos históricos mantêm o escopo e a forma original. |
| MRET-07 | 32 notas ativas, vagas após expiração e coleta em lotes | Quota permanece por perfil, lotes são ordenados e limitados e uma tarefa de coleta pendente não disponibiliza conteúdo vencido. |

Execute `python3 -m unittest discover -s tests -p 'test_memory_retention_contract.py'`
para exercitar o modelo de referência e o protótipo de SQL SQLite.
Essa suíte verifica a política proposta. A migração do produto,
os handlers e o Studio serão verificados nos lotes de implementação.
