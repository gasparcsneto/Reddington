# Persistência de inferência local por perfil

A migração SQLite 9 acrescenta `model_turns` e um índice de expiração
para tentativas ativas. O histórico determinístico, as notas e as
concessões existentes mantêm seus formatos. A verificação e o backup
reconhecem o novo esquema.

A admissão exige escopo de perfil, concessão do modelo e uma verificação
da sessão viva fornecida pelo chamador. Uma transação imediata valida
a skill concedida na geração pedida, carrega a nota do próprio perfil e
registra a tentativa com prazo de 45 segundos. Uma chave registrada
permanece consultável quando o slot está ocupado. A repetição de pedido
usa um digest versionado e devolve o recibo existente sem materializar
uma segunda cópia do contexto. Pedidos divergentes conflitam. A troca
de configuração da ponte não muda a identidade de um pedido anterior.

O SQLite guarda o digest do pedido, um digest do vínculo privado ao
login, referência e geração da skill, chave e horário da nota e
metadados da tentativa. O prompt original e os valores da nota e da
skill saem da admissão apenas no objeto privado de despacho. Consultar
o recibo exige escopo de perfil e não revela os digests internos.

Uma conclusão confirma o ID de tentativa, o perfil, o vínculo ao login,
o estado e o prazo antes de gravar a resposta. O cancelamento e a falha
usam categorias fixas. Vence a primeira transição terminal. Recuperar
tentativas vencidas as marca como interrompidas, sem disparar outro
processo na mesma chave. A confirmação admite até 64 KiB de texto
UTF-8 e mantém contadores ausentes como ausentes.

Este lote fornece o store. A próxima etapa liga as barreiras de login,
o slot do supervisor e a ponte local às operações. A validação do
prompt composto e do contexto efetivo do modelo pertence ao despacho.

## Evidência reproduzível

`cargo test --locked --test durable model_turns` exercita uma migração
de v8, consultas isoladas, duas conexões concorrentes, conflito de
chave e de geração, memória privada, cancelamento que concorre com
conclusão, vencimento, backup e reabertura. Os testes chamam o store
com relógio e identidades de teste. Não iniciam um modelo.

[Contrato e casos HTTP futuros](profile-inference-contract.md) ·
[Checkpoint RADES](../rades/profile-inference-store-state.json)
