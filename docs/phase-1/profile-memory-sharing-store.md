# Concessões de memória no store SQLite

A migração v11 atribui revisões opacas às notas existentes, preservando suas
chaves, valores, prazos e formato da leitura privada. A revisão tem 128 bits,
é gerada pelo SQLite e tem unicidade verificada no banco. Uma inserção cria
uma revisão, uma atualização a substitui e a exclusão remove a revisão.
A tabela de concessões guarda referências e metadados. O valor permanece
na nota do perfil de origem.
[Migração e operações](../../src/memory_sharing.rs) · [Contrato](profile-memory-sharing.md)

O store recebe o principal de perfil e a lista de filiações atuais do
chamador. A API futura precisa construir essa lista a partir da configuração
de identidade e verificar a sessão sob sua barreira. Criação e revogação
usam transações imediatas. Leituras e páginas conferem as duas filiações,
o destinatário exato, a revisão vigente e os prazos na mesma instrução.
O catálogo retorna metadados com cursor exclusivo, com até 16 resultados.
O acesso direto por ID devolve a nota somente sob a concessão conferida.

A emissão admite até 32 concessões ativas por perfil de origem ou de
destino e até 128 registros retidos por perfil de origem. A repetição
idêntica de uma concessão vigente devolve o mesmo ID. Revogação mantém o
registro para rejeitar repetição até o prazo original. A limpeza por
perfil no momento da emissão remove os registros vencidos desse perfil.
Uma operação de coleta disponível no store remove até 128 vencidos por
chamada. A integração HTTP ainda precisa acionar a coleta periódica.

## Recuperação gerenciada

O comando existente `backup` tira o snapshot para um arquivo privado e
marca as concessões como revogadas na cópia temporária antes de publicar
o arquivo. Isso cobre a recuperação documentada iniciando o servidor
pela cópia verificada. Os registros revogados ficam na cópia durante o
prazo de deduplicação. A nota privada e os estados duráveis existentes
continuam recuperáveis. O teste confirma que o banco de origem conserva
sua autorização ativa e que a cópia rejeita leitura e repetição de emissão.
Uma cópia bruta do arquivo SQLite segue a política de acesso do operador.
[Fluxo de backup](../../src/backup.rs) · [Uso](implementation.md)

## Verificação

`cargo test --locked --test durable memory_sharing` executa os casos de
migração real, revisão após atualização e exclusão, destinatário e filiação,
expiração, paginação, repetição concorrente, revogação, quotas e recuperação.
O incremento implementa o store para futuras rotas autenticadas. A emissão
pelo Studio e o uso em turnos locais permanecem nas tarefas subsequentes.
[Testes](../../tests/durable/memory_sharing.rs) ·
[Evidências](evidence/profile-memory-sharing-store.json)
