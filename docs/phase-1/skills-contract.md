# F1-SKILLS-CONTRACT · Skills locais e versionadas

Uma skill v1 contém texto local em `SKILL.md` e seu manifesto em
`manifest.json`. O operador cadastra um rascunho imutável, confirma
a publicação da referência revisada e concede a revisão publicada
a um perfil conhecido. O perfil descobre as skills concedidas por
metadados e seleciona explicitamente a revisão desejada. A ativação
para um turno futuro recebe o conteúdo em uma seção de contexto
com confiança de dado.

O recorte reaproveita os achados de descoberta e separação de vistas
do Hermes v1.0.3 no SHA `0d1146454c1f98757ec420f14ab480c29dc8367e`.
A rodada H3 testou descoberta em fixtures. Aprendizado, instalação
e proveniência externa têm evidência estática no inventário. O pacote,
a máquina de estados e o modelo executável abaixo são próprios do
Reddington. [Parecer da Fase 0](../../audit/continuity-003.md) ·
[Inventário Hermes](../../audit/feature-parity/matrix.csv)

## Formato e identidade do artefato

| Campo | Contrato v1 |
|---|---|
| Pacote | Objeto JSON UTF-8 com `manifest` e `markdown`, ambos obrigatórios. O segundo preserva o texto de `SKILL.md`. Limite bruto do envelope de 128 KiB. |
| Manifesto | `schema_version` é o inteiro JSON `1`. `id` tem 1 a 64 caracteres ASCII alfanuméricos, hífen ou sublinhado. `title` tem entre 1 e 120 bytes UTF-8 e pelo menos um caractere fora de espaços em branco. |
| Texto | De 1 a 16.384 bytes UTF-8, com conteúdo além de espaços em branco. Preserva linhas, espaços e Unicode do autor. Os únicos caracteres de controle C0 permitidos são tabulação, LF e CR. DEL fica fora do formato. |
| Validação | A validação semântica aplica os limites em bytes, proíbe chaves repetidas e exige campos exatos. Tags, links, front matter e blocos de código são tratados como texto. |
| Referência | Tripla `(skill_id, revision, package_sha256)`. A revisão é inteira positiva, atribuída pelo servidor sob escrita serializada. A comparação do identificador diferencia maiúsculas e minúsculas. |
| Proveniência local | Origem fixa `operator_upload`, ator autenticado, data de cadastro emitida pelo servidor e hash calculado dos bytes recebidos. A publicação registra o revisor na trilha local. |

O pacote vem do corpo da operação de cadastro. O recorte aceita um
manifesto e um texto com nomes fixos. O operador escolhe as permissões
pela operação de concessão. Campos extras como `tools`, `profile`,
`entrypoint` e `source_url` tornam o pacote inválido. Caminhos e URLs
que apareçam em `SKILL.md` permanecem texto durante importação,
revisão e leitura. O esquema JSON define a estrutura. O modelo
exercita também a validação semântica.

Para calcular o digest, compute primeiro o SHA-256 dos bytes UTF-8
exatos do texto e represente-o como hex minúsculo. Serialize um objeto
JSON compacto na ordem `schema_version`, `id`, `title`,
`markdown_sha256`, com Unicode em UTF-8 e os escapes obrigatórios
do JSON. Calcule SHA-256 da concatenação do prefixo UTF-8
`reddington:skill-package:v1\n` com esse JSON. O digest permanece
estável diante de reordenação e espaçamento no envelope. Alterar
os finais de linha de `SKILL.md` altera o digest.

O vetor da fixture de referência resulta em
`64b6402ee19e48faa0d8127e96f70b3f5a18127e0cbee9b8e5498455bf004304`.
[Esquema](skill-package-v1.schema.json) ·
[Fixture UTF-8](../../tests/fixtures/skill-package-v1.json)

## Operações e transações

| Operação | Sujeito e condição | Efeito proposto |
|---|---|---|
| Cadastrar rascunho | Operador autenticado ativo, pacote válido e `expected_head` igual ao último número atribuído ao id. Um id novo espera zero. | Persiste corpo, referência e proveniência imutáveis. Avança o número e grava `skill.drafted` no mesmo commit. |
| Inspecionar revisão | Operador autenticado ativo apresenta a referência exata. | Exibe título, fonte, revisão, digest e texto em apresentação literal. |
| Publicar revisão | Operador autenticado ativo confirma a tripla exata do rascunho que ainda é o mais recente desse id. | Registra publicação e `skill.published` atomicamente. O mesmo operador pode cadastrar e revisar. Um rascunho posterior exige nova confirmação. |
| Conceder perfil | Operador ativo, perfil conhecido, revisão publicada e `expected_generation` igual à geração atual de `(perfil, skill_id)`. | Vincula o perfil à revisão exata, incrementa a geração e grava `skill.granted`. A primeira concessão espera zero. |
| Revogar perfil | Operador ativo confirma a geração atual. | Limpa o vínculo, incrementa a geração e preserva sua marca persistente. Grava `skill.revoked` com a referência revogada. |
| Descobrir | Sessão ativa vinculada ao perfil solicitado. | Lista identificador, título, revisão e digest de concessões ativas do perfil, em ordem estável. |
| Resolver e carregar | Sessão ativa do mesmo perfil, referência publicada com concessão correspondente e geração ainda vigente. | Retorna o texto literal e a referência para a seção de contexto de confiança limitada. |

Publicar uma revisão deixa as concessões anteriores vinculadas a seus
digests. Para trocar ou voltar a uma revisão previamente publicada,
o operador concede explicitamente sua referência no perfil desejado.
Cada par perfil e identificador tem uma concessão ativa por vez.
Uma alteração que repete a referência atual com a geração atual
reutiliza o estado e a trilha. Uma operação concorrente que já avançou
a geração força releitura e nova decisão. A marca da revogação impede
que uma confirmação atrasada reative uma concessão.

O serviço obtém ator, papel e perfil da sessão local. O destino de
uma concessão pertence à configuração autorizada de perfis. As
operações de operador e perfil exigem identidade configurada. Tanto
uma referência ausente quanto uma referência fora da concessão
produzem a mesma recusa para o perfil. A operação de operador para
inspeção de rascunho é separada da admissão de contexto em turno.
Em erro de transporte após escrita, a leitura da revisão ou do
vínculo e da trilha permite reconciliar o resultado.

O lote de implementação usa SQLite, chaves compostas para revisões
e concessões e transações imediatas para comparar geração e gravar
o evento junto com a mudança. A trilha registra ação, ator, referência,
tempo e, quando aplicável, perfil e geração. Texto da skill,
credenciais e identificadores internos de sessão ficam fora dos
eventos. Revisões e trilha permanecem disponíveis para operação e
recuperação sob a política de acesso local.

## Limite de autoridade no contexto

A skill carregada é um anexo identificado por proveniência e marcado
como `untrusted_skill_text`. Identidade, configuração do workspace,
políticas do perfil e escopo do turno ficam sob controle do servidor.
A autorização de ferramenta é obtida pela interseção das ferramentas
registradas, permitidas para o perfil e habilitadas para o turno.
As chamadas permanecem sujeitas à validação de esquema e às aprovações
de efeito da operação. Texto publicado, front matter e resposta do
modelo têm a mesma ausência de autoridade para ampliar esses limites.

O runtime verifica a sessão e a concessão atuais imediatamente antes
da admissão de contexto. A referência resolvida carrega a geração para
a comparação final. Se a revogação vence a barreira, a admissão é
recusada mesmo que a versão tenha sido concedida de novo. Um turno já
admitido pode ter entregue o texto ao provedor. Seus pedidos de
ferramenta seguem a política vigente. Uma cache futura precisa filtrar
por perfil, revisão, digest e geração, com controle de sessão no uso.
A montagem do contexto deve aplicar os limites do modelo além do
limite do artefato. O recorte admite uma referência explícita por
turno quando essa integração for implementada.

## Evidências e próximo lote

| Caso | Critério exercitado no modelo |
|---|---|
| SKC-01 | Vetor SHA-256 estável diante da serialização, sensível aos bytes do texto. Manifesto excessivo, caminhos, campos de autoridade, Unicode inválido e bytes acima do limite são rejeitados. |
| SKC-02 | Publicação requer operador ativo e referência corrente. Revisão posterior bloqueia decisão antiga. Rascunhos e revisões novas conservam seus bytes. |
| SKC-03 | O catálogo do perfil lista metadados concedidos. Acesso cruzado e leitura de rascunho por perfil são recusados. |
| SKC-04 | A nova versão fica sem acesso até ser concedida. A troca da geração invalida a admissão antiga, e uma sessão revogada perde o acesso. |
| SKC-05 | Conteúdo de uma skill publicada tenta pedir outros privilégios. O anexo conserva a origem, e a política recusa ferramentas fora da interseção autorizada. |
| SKC-06 | Cadastro, publicação, concessão e revogação deixam eventos atribuídos, sem o corpo de `SKILL.md`. |

A evidência é um modelo determinístico em memória. A simulação serial
exercita os mesmos valores de comparação que o futuro store deve
aplicar em uma transação por operação. A concorrência SQLite,
autenticação HTTP e injeção controlada de contexto pertencem aos
respectivos lotes de implementação. A validação roda em Python
com zero chamadas a provedores.

`F1-SKILLS-STORE` implementa persistência SQLite, migração,
concessão e revogação transacionais e trilha. Sua aceitação inclui
disputas entre conexões, reabertura de banco, recusa de acesso cruzado,
revogação com geração e separação de texto e autoridade.
[Modelo e ensaios](../../tests/test_skills_contract.py) ·
[ADR 0007](../decisions/0007-local-skill-revisions.md)
