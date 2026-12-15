# Índice semântico privado no SQLite

A Continuidade 053 acrescenta o schema SQLite v14. Perfis existentes
mantêm notas, revisões, concessões e recibos. O índice inicia sem
configuração e exige habilitação explícita por perfil com fingerprint
SHA-256 e dimensão de 1 a 1.024. Aplicar a mesma configuração preserva
o progresso. Trocar, desabilitar ou reconstruir muda a geração e
descarta o trabalho e os vetores anteriores. O store recebe um
fingerprint de um modelo que o chamador qualifica.
[Implementação](../../src/memory_embeddings.rs)

## Reserva, publicação e consulta

Uma transação de escrita reserva uma única revisão e devolve o texto ao
chamador com um token de reserva. O prazo inicial é de 30 segundos.
O cálculo ocorre fora da transação. Publicação exige o mesmo perfil,
revisão, geração, token e vigência. Uma reserva expirada pode ser
retomada com outro token e consome o limite de três tentativas.
Falhas transitórias antes do prazo aguardam 1 ou 2 segundos antes das
tentativas seguintes. Uma falha terminal impede novas tentativas para
a revisão até uma edição ou reconstrução.

Editar uma nota elimina seu derivado na transação da revisão. Remover a
nota ou recolher uma nota expirada também elimina a reserva e o vetor.
A expiração é inclusiva na consulta e no commit, mesmo antes da coleta.
O ranking verifica a geração em um snapshot, filtra o perfil e as
revisões vigentes e ordena pelo cosseno decrescente e pela chave nos
empates. O store normaliza vetores finitos para float32 little-endian,
acumula em float64 e retorna até 16 resultados com metadados. A resposta
`indexing` indica alguma nota vigente sem vetor, inclusive quando uma
revisão esgotou suas tentativas.

## Cópias gerenciadas

O comando de backup saneia a cópia temporária antes de publicá-la.
O snapshot descarta configurações, reservas e vetores, é compactado
quando tinha modelos configurados e passa pela verificação de integridade
e ausência de derivados. A base ativa preserva seu índice. Restaurar
preserva as notas e requer habilitação explícita para reconstruir
somente as revisões ainda vigentes. O apagamento físico do arquivo
ativo, do WAL e de cópias anteriores depende da retenção do host.
[Backup](../../src/backup.rs)

## Validação e continuidade

Seis testes Rust em bancos SQLite verificam migração v13, isolamento e
ordenação, expiração e edição, troca de modelo, disputa entre conexões,
recuperação após interrupção e exclusão de derivados do backup.
O teste de backup também procura o vetor conhecido nos bytes da cópia
publicada. O teste de recuperação distingue falha terminal do
esgotamento de tentativas. O supervisor local é o próximo lote e precisa
integrar manifesto, isolamento, limites e autorização antes da API.
[Testes](../../tests/durable/memory_embeddings.rs) ·
[Evidência](evidence/profile-memory-semantic-store.json) ·
[Checkpoint](../rades/profile-memory-semantic-store-state.json)
