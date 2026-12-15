# Turnos locais com memória compartilhada

`POST /api/agents/{profile}/{session}/shared-model-turns` recebe `request_key`,
`input` e a referência `grant_id`. O destino precisa ser o perfil do login
e estar autorizado na configuração do modelo local. O servidor exige o
guard de contexto e a sessão vigente. A referência só participa de uma
nova admissão se a nota e a concessão estiverem vigentes e o destinatário
exato possuir `read_and_local_turn`. A consulta SQLite verifica as filiações,
a revisão da nota e a permissão dentro da transação de admissão. O prazo
é o menor entre a janela de 45 segundos e o prazo da concessão, limitado
ao prazo da nota no momento da emissão.
[Admissão](../../src/shared_model_turns.rs) · [Concessões](profile-memory-sharing.md)

O mesmo supervisor de inferência local usa o slot de execução, o limite
de tempo, a sessão viva e o encerramento por desconexão. A nota entra como
referência de confiança limitada. O fluxo aceita texto do modelo e não
executa ferramentas. A autorização vincula o snapshot à admissão. Revogar
a concessão afeta novas admissões e não recupera dados de um stream que já
os entregou. Os resultados são transitórios na API do turno compartilhado.
[Supervisor e stream](../../src/profile_inference.rs)

O esquema SQLite v13 guarda os recibos compartilhados em tabela própria.
O namespace deriva da conta, do perfil e da filiação. `GET` sobre o mesmo
caminho com `/{request_key}` retorna estado, origem, revisão, referência,
prazo e métricas disponíveis. A conclusão guarda razão e uso. O prompt,
o valor da nota e o texto gerado não são gravados no recibo. Repetir o
pedido original devolve metadados e não cria outro despacho. Alterar o
pedido sob a mesma chave recebe `409`. Outro principal no mesmo perfil
recebe `404` em uma consulta ao recibo. A leitura de recibo privado usa sua
rota e histórico existentes.

## Verificação

`cargo test --locked --test durable shared_model_turns` verifica permissão,
prazo, revogação, filiação, isolamento dos recibos e recuperação. Após
`cargo build --locked`, `python3 tests/shared_model_turn_smoke.py` executa
o protocolo HTTP com um peer de teste e confirmação de cancelamento após
desconexão durante o stream. A opção `--real` usa os artefatos fixados por
hash em `tests/llama_fixture.py`, por meio de `REDDINGTON_TEST_LLAMA_ARCHIVE`
e `REDDINGTON_TEST_GGUF`. Execute o modo real em namespace só com loopback.
Os dois ensaios verificaram cancelamento após o primeiro fragmento de texto.
No turno local concluído, o provedor registrou 132 tokens de entrada e 13
de saída. O recibo não registra contagem para o turno cancelado.
O Studio permite selecionar a concessão e recuperar o recibo compartilhado.
[Studio](studio-shared-memory-turns.md)
[Ensaio](../../tests/shared_model_turn_smoke.py) ·
[Evidências](evidence/shared-memory-local-turns.json) ·
[Checkpoint](../rades/shared-memory-local-turn-state.json)
