# ADR 0007 · Skills locais com revisão imutável e concessão por perfil

**Estado** · Contrato proposto, validado em modelo determinístico.

## Contexto

O Reddington precisa admitir `SKILL.md` local e vincular instruções a
turnos autenticados. O sistema já distingue a identidade do operador,
a sessão de perfil, o provedor, as ferramentas e a aprovação de efeitos.
Habilidades aprendidas e importadas trazem conteúdo de origem variável.
A descoberta por metadados precisa preservar o escopo da leitura.

## Decisão

O primeiro pacote usa manifesto JSON estrito e texto UTF-8 literal.
O cadastro atribui uma revisão imutável. A publicação confirma o
digest da revisão. A concessão para um perfil vincula uma revisão
publicada a uma geração independente. Revogar ou substituir o vínculo
avança a geração. Carregar o conteúdo para um turno exige uma nova
verificação da sessão, da referência e da geração.

A integração de contexto mantém a skill em uma seção de dado com
proveniência. A política de ferramentas permanece derivada da
configuração confiável do servidor, do perfil e do turno. Artefatos de
identidade, instruções operacionais e configuração de ferramentas
têm seus próprios contratos de admissão e autoridade.

## Alternativas consideradas

| Alternativa | Custo ou consequência |
|---|---|
| Descobrir arquivos em diretórios locais e abrir o caminho a cada turno | A leitura carrega o estado corrente do filesystem. Revisão reprodutível e validação de caminhos exigem uma camada de snapshot. |
| Aprovar por id e carregar a última publicação | Uma atualização propaga bytes novos para perfis que revisaram uma versão anterior. |
| Revisão imutável e concessão explícita no SQLite | A versão usada continua reproduzível, e atualizações e revogações têm registros verificáveis. Operadores precisam conceder explicitamente novas versões. |

A terceira opção cabe no núcleo local e reutiliza a identidade e o
padrão de transações existentes. Um feed do marketplace, transferência
de artefatos entre instâncias, extensão do formato e revisão de
sugestões aprendidas serão avaliados em seus próprios incrementos.
[Contrato e evidências](../phase-1/skills-contract.md)

## Implementação do registro

A migração SQLite 8 materializa as chaves compostas de revisão,
publicação e concessão. Escrita de evento e decisão compartilham a
transação. A leitura de conteúdo usa perfil, digest, revisão e geração
na mesma consulta. A integração HTTP deve fornecer identidade viva
e alinhar a restauração de backups com as revogações posteriores.
[Registro e evidências](../phase-1/skills-store.md)

## Interface HTTP

O operador publica e concede por funções explícitas da API. A leitura
do perfil usa a referência e a geração fornecidas pelo catálogo, sob
a barreira de sessão da identidade local. O upload passa o pacote
JSON original para a validação do store, com limite de 128 KiB.
[Evidência do contrato HTTP](../phase-1/skills-api.md)

## Contexto do turno

O turno determinístico aceita uma seleção explícita de referência
e geração. A identidade do perfil e a concessão são revalidadas na
admissão SQLite sob a barreira de sessão. O anexo segue em um campo
próprio do contexto, com confiança de dado. O recibo recupera a
seleção da requisição persistida no esquema v8.
[Turno e evidências](../phase-1/skills-turn-context.md)

## Seleção no Studio

O perfil revisa o texto literal da revisão concedida e confirma a seleção
antes de enviar o turno. A confirmação se aplica à referência imutável e à
geração vistas. Depois de uma recusa por revogação, a atualização do
catálogo exige nova escolha. O Studio mostra a proveniência a partir do
recibo.
[Studio e evidências](../phase-1/studio-skill-turn.md)

## Administração no Studio

O operador revisa a referência fixada, o conteúdo literal e a origem
antes de publicar. A troca de concessão exige carregar o estado
corrente do perfil. Após conflito de geração, o Studio descarta a vista
para que uma nova operação use um estado consultado explicitamente.
[Administração e evidências](../phase-1/studio-skill-admin.md)

## Descoberta administrativa

O catálogo lista revisões em páginas limitadas, com metadados e
proveniência, sob a mesma barreira de sessão das demais rotas do
operador. O cursor usa identificador e revisão. A inspeção exige a
referência com digest e é a única leitura de catálogo que carrega
o texto. O perfil mantém sua vista de concessões.
[Catálogo e evidências](../phase-1/skills-admin-catalog.md)
