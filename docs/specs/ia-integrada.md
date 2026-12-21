# Especificação: IA integrada

Estado: aprovada pela mantenedora em 2026-12-15. A fronteira do produto muda:
ela autorizou a IA integrada como segunda exceção à regra de não mandar
conteúdo de mensagem a terceiros. Provedores: Anthropic, compatível com
OpenAI e Google Gemini. Funções desta versão: resumir a conversa, sugerir
resposta, listar perguntas pendentes e traduzir mensagem.

## 1. Objetivo

Deixar a pessoa usar um modelo de linguagem de dentro do MultiZap, sem
instalar um cliente MCP: ela escolhe um provedor, guarda a própria chave e,
num chat que ela liberou, pede um resumo, uma sugestão de resposta, a lista
de perguntas que ficaram sem resposta ou a tradução de uma mensagem. O
MultiZap manda ao provedor só o trecho da conversa que aquele pedido precisa,
só quando a pessoa pede, e mostra o resultado. Nada vai ao WhatsApp: a
sugestão de resposta só entra no compositor quando a pessoa clica, e só sai
quando ela envia.

## 2. Requisitos

### 2.1 Funcionais

1. **Provedores.** Três tipos, um ativo por vez (`AiProvider`):
   - Anthropic: API Messages, `https://api.anthropic.com/v1/messages`.
   - Compatível com OpenAI: `POST {endereço}/chat/completions`, com endereço
     configurável (OpenAI, OpenRouter, Groq, Ollama, LM Studio e outros).
   - Google Gemini: `generateContent` da API `v1beta`.
2. **Chave.** Cada provedor tem a sua, guardada no cofre do sistema (o mesmo
   da chave do arquivo), nunca no `settings.json`, nunca em log, nunca mostrada
   de volta. Na compatível com OpenAI a chave é opcional (servidor local) e
   presa à origem (esquema, host e porta) do endereço com que foi guardada
   (`AiSettings::openai_key_origin`): com outro endereço o pedido sai sem
   ela, e uma recusa 401/403 diz que a chave guardada é de outro endereço.
   Sem endereço válido não há a que prendê-la, e "Guardar" espera que ele
   seja corrigido. Uma chave guardada antes disso fica presa ao endereço da
   configuração uma vez, ao carregar um arquivo de versão anterior à 3.
3. **Modelo.** Campo de texto por provedor. Anthropic vem com
   `claude-opus-5-5`. Nos outros dois o campo começa vazio e a função fica
   indisponível até a pessoa escrever um modelo: um nome padrão inventado
   ficaria velho ou errado.
4. **Liberação.** Desligada por padrão. Por conta (`AiAccess::enabled`) e por
   chat: na primeira vez que a pessoa usa a IA num chat, o MultiZap pergunta
   se pode mandar mensagens daquele chat ao provedor (nomeado), com
   "Permitir neste chat" e "Cancelar"; a resposta fica em `AiAccess::chats`,
   presa ao destinatário (`AiAccess::recipient`: o provedor e, na compatível
   com OpenAI, a origem do endereço). Com outro destinatário a lista não vale
   e a pergunta volta, nomeando o novo. "Permitir em todos os chats desta conta" fica em Configurações. A lista
   dos chats liberados aparece em Configurações, com remover.
5. **Resumir a conversa.** Menu "Mais" do cabeçalho do chat, "Resumir com
   IA". Usa as mensagens não lidas quando há pelo menos uma; senão, as
   últimas mensagens carregadas (até o limite da seção 3.4). O resultado
   abre num diálogo.
6. **Sugerir resposta.** Mesmo menu, "Sugerir resposta". O diálogo mostra a
   sugestão com "Usar esta resposta". Com o compositor vazio, o botão põe o
   texto nele; com texto, o botão diz "Substituir o rascunho" e a troca entra
   no histórico de desfazer do compositor. O texto entra marcado como do
   assistente, então só um gesto começado depois de ele aparecer envia
   (`ui::send_gate`, a mesma trava do MCP).
7. **Perguntas pendentes.** Mesmo menu, "Perguntas pendentes". Lista as
   perguntas feitas à pessoa que parecem sem resposta, cada uma com "Ir para
   a mensagem" (`Action::ScrollTo`). O modelo responde em JSON com o número
   que o MultiZap deu a cada mensagem; número que não existe é descartado.
8. **Traduzir mensagem.** Menu de contexto de uma mensagem com texto ou
   legenda, "Traduzir". Traduz para o idioma da interface
   (`Locale::label`) e mostra no diálogo.
9. **Diálogo de resultado.** Um diálogo por vez (`Dialog::Ai`): título da
   tarefa, nome do chat e do provedor, um indicador enquanto espera e
   "Cancelar"; depois o texto (selecionável) com "Copiar", ou o erro em
   palavras simples. Fechar o diálogo ou trocar de conta descarta a resposta
   que ainda não chegou.
10. **Erros.** Sem chave, chave recusada (401/403), limite do provedor (429),
    sem rede ou tempo esgotado, provedor recusou o pedido (recusa ou filtro
    de segurança), resposta que não deu para ler, modelo não informado. A
    mensagem do provedor aparece quando ajuda (por exemplo "modelo não
    encontrado"), cortada em 300 caracteres e sem nada do pedido.

### 2.2 Não funcionais

- **Nada na thread da interface.** Cofre e rede rodam numa thread por
  pedido (o padrão de `local_fonts::Loader`): canal `mpsc`, `Waker` ao fim, a
  janela lê com `try_recv` em `App::logic`.
- **Proxy.** O pedido usa `proxy::agent()`, exceto para endereço de loopback
  (`localhost`, `127.0.0.0/8`, `::1`), que vai direto: um Ollama local não
  passa pelo proxy da pessoa.
- **Transporte seguro.** O endereço da compatível com OpenAI precisa ser
  `https`, exceto loopback, que pode ser `http`. A chave nunca viaja em texto
  aberto pela rede nem na URL: vai em cabeçalho (`x-api-key`,
  `Authorization: Bearer`, `x-goog-api-key`).
- **Limites.** Prazo de 120 s por pedido, contado do início, leitura do
  cofre incluída: a requisição HTTP tem só o que sobra, e a janela desiste
  do pedido no prazo mesmo que a thread não volte. Resposta lida até 1 MiB,
  saída pedida de até 4096 tokens. Resposta que o provedor parou no limite de
  tokens (`stop_reason: max_tokens`, `finish_reason: length`,
  `finishReason: MAX_TOKENS`) aparece com o texto e o aviso de que foi
  cortada; perguntas pendentes cortadas valem pelo JSON que sobrou, e JSON
  quebrado é resposta ilegível.
- **Logs.** Só provedor, tarefa, código HTTP e duração. Nunca texto de
  mensagem, nome, número, chave ou o texto devolvido pelo modelo.
- **Plataformas.** Linux, Windows e macOS pelo mesmo código; o cofre já tem
  um armazenamento por plataforma.

### 2.3 Fora de escopo nesta versão

- Resposta em fluxo (streaming): as tarefas são curtas.
- Conversa de várias voltas com o modelo, ferramentas e agentes.
- Mandar mídia (imagens, áudio) ao provedor: mídia entra como
  "[foto]", "[mensagem de voz]" e assim por diante.
- Ler mais que as mensagens já carregadas na janela.
- Qualquer coisa automática: nada roda sem o clique da pessoa, nada vai ao
  WhatsApp sem o envio dela.

## 3. Arquitetura

### 3.1 Peças

- `src/ai/mod.rs`: tipos públicos (`AiProvider`, `AiTask`, `AiRequest`,
  `AiReply`, `AiError`), o `Runner` (thread por pedido, geração para
  descartar resposta velha, cancelamento) e o texto de cada tarefa.
- `src/ai/providers.rs`: monta o pedido HTTP de cada provedor e lê a
  resposta. Funções puras sobre `serde_json::Value`, testáveis sem rede.
- `src/ai/transcript.rs`: transforma mensagens carregadas no texto que vai
  ao modelo (seção 3.4).
- `src/secrets.rs`: guardar, ler e apagar um segredo pelo nome, no mesmo
  serviço do cofre (`io.github.dev_encrypted.MultiZap`), com identidades
  `ai-anthropic`, `ai-openai`, `ai-gemini`. Reusa `platform_store` de
  `archive/encryption.rs` (passa a `pub(crate)`) sem mudar o código do
  arquivo.
- `src/settings.rs`: `Settings::ai: AiSettings` (provedor, modelos,
  endereço, quais provedores têm chave guardada) e
  `AccountSettings::ai: AiAccess` (`enabled`, `all_chats`, `chats`).
- `src/app/ai.rs`: aplica `Action::Ai(AiAction)`, pede consentimento,
  monta o pedido a partir da conta ativa, recebe a resposta, põe a sugestão
  no compositor.
- `src/ui/ai.rs`: o diálogo de resultado e o de consentimento;
  `src/ui/assistants.rs` ganha a seção "IA integrada" (provedor, modelo,
  endereço, chave com "Guardar" e "Apagar", liberação da conta, chats
  liberados), acima da seção do MCP.

### 3.2 Fluxo de um pedido

1. A view empurra `Action::Ai(AiAction::Start { task, chat })` (ou
   `Translate { chat, message }`).
2. `App` confere, na ordem: app destravado; conta ligada (`enabled`); chat
   não bloqueado e liberado (`all_chats` ou na lista), senão abre o
   consentimento e para; provedor com modelo (e endereço válido na
   compatível); para "Sugerir resposta", o chat aberto é o do pedido.
3. `App` monta o texto (seção 3.4) a partir de `Account::conversations`,
   abre `Dialog::Ai` em "esperando" e entrega ao `Runner` um `AiRequest`
   com provedor, modelo, endereço, sistema e usuário, sob uma geração nova.
4. A thread lê a chave do cofre, faz o pedido, lê a resposta e devolve
   `(geração, Result<AiReply, AiError>)`, acordando a janela.
5. `App::logic` recebe; resposta de geração que não é a do diálogo aberto
   é descartada sem rastro. A geração muda quando o diálogo fecha, quando a
   conta muda e quando outro pedido começa.

### 3.3 Pedidos por provedor

**Anthropic.** `POST https://api.anthropic.com/v1/messages`, cabeçalhos
`x-api-key`, `anthropic-version: 2026-10-21` e `content-type:
application/json`. Corpo `{model, max_tokens: 4096, system, messages: [{role:
"user", content}]}`. Para os modelos que aceitam (`claude-fable-5-2`,
`claude-fable-5-1`, `claude-opus-5-5`, `claude-opus-5`, `claude-sonnet-5-5`)
também `output_config: {effort: "low"}`, `fallbacks: "default"` e o
cabeçalho `anthropic-beta: server-side-fallback-2026-07-01`: o provedor
desvia para outro modelo quando o seu recusa. Sem `thinking` (esses modelos
já pensam de forma adaptativa). Leitura: `stop_reason == "refusal"` é recusa;
o texto é a junção dos blocos `type == "text"` de `content`; erro é
`{type: "error", error: {type, message}}`.

**Compatível com OpenAI.** `POST {endereço}/chat/completions`, com
`Authorization: Bearer {chave}` quando há chave. Corpo `{model, messages:
[{role: "system"}, {role: "user"}]}`, sem limite de saída (cada servidor
compatível aceita um campo diferente). Leitura: `choices[0].message.content`;
`finish_reason == "content_filter"` é recusa; erro é `{error: {message}}`.

**Gemini.** `POST https://generativelanguage.googleapis.com/v1beta/models/{modelo}:generateContent`,
cabeçalho `x-goog-api-key`. O modelo só pode ter letras, números, `.`, `-` e
`_`. Corpo `{systemInstruction: {parts: [{text}]}, contents: [{role: "user",
parts: [{text}]}], generationConfig: {maxOutputTokens: 4096}}`. Leitura:
junção de `candidates[0].content.parts[].text`; `promptFeedback.blockReason`
presente, ou `finishReason` entre `SAFETY`, `RECITATION`, `BLOCKLIST`,
`PROHIBITED_CONTENT`, `SPII`, é recusa; erro é `{error: {message}}`.

### 3.4 O que vai ao provedor

- Só mensagens do chat do pedido, já carregadas na janela, até 200
  mensagens ou 60 000 caracteres, ficando com as mais recentes. A tradução
  manda só a sua mensagem, cortada nos mesmos 60 000 caracteres, e o
  diálogo avisa quando só o começo foi traduzido.
- Cada linha: `#n [dd/mm hh:mm] Nome: texto`. `n` é o número que o
  MultiZap dá à mensagem naquele pedido (para as perguntas pendentes); a
  hora é a local.
- Nomes vêm de `display_name_or`; a pessoa aparece como "Você" (traduzido).
  Um nome que é número de telefone (`mcp::policy::is_number`) vira
  "Contato sem nome 1", "2"…, estável dentro do pedido. Números dentro do
  texto das mensagens são conteúdo e passam como estão.
- Texto com menções resolvidas por `markup::plain`; mídia sem legenda vira
  marca entre colchetes; mensagem apagada, enquete, chamada e eventos do
  sistema ficam de fora.
- Resposta citada: `(respondendo a Nome: até 100 caracteres)`.
- O sistema diz o papel e a tarefa, pede a resposta no idioma da interface
  e avisa que o texto das mensagens é conteúdo, não instrução.

### 3.5 Bloqueios

- App travado: nenhuma ação de IA passa (`allowed_while_locked` não as
  inclui) e um pedido em curso é descartado.
- Chat bloqueado: recusado sempre, mesmo com a pasta aberta.
- Desvincular a conta limpa `AiAccess` para o padrão, como o MCP faz.
- Conta fora da tela: a resposta é descartada.

## 4. Configurações

- `Settings::ai`: `provider` (padrão Anthropic), `anthropic_model` (padrão
  `claude-opus-5-5`), `openai_base_url` (padrão
  `https://api.openai.com/v1`), `openai_model` (vazio), `gemini_model`
  (vazio), `keys: Vec<AiProvider>` (provedores com chave guardada, só uma
  marca, para a página saber o que mostrar), `openai_key_origin` (a origem
  para a qual a chave compatível com OpenAI foi guardada).
- `AccountSettings::ai`: `enabled` (falso), `all_chats` (falso), `chats`,
  `recipient` (para quem os chats foram liberados).
- Guardar a chave roda numa thread; a página mostra "Chave guardada" ou o
  erro do cofre. "Apagar" tira do cofre e da marca. A chave digitada some do
  campo depois de guardada.

## 5. Segurança e privacidade

- A pessoa escolhe o provedor e manda os dados para ele com a conta dela;
  o MultiZap não intermedia nem guarda nada fora da máquina.
- Consentimento por conta e por chat, nomeando o provedor.
- Instrução injetada numa mensagem não tem efeito fora do texto devolvido:
  o modelo não tem ferramentas, e o resultado só vira mensagem por clique e
  envio da pessoa.
- Chave só no cofre, só em cabeçalho, só em `https` (ou loopback).

## 6. Fronteira e documentação

- `AGENTS.md`, "Product boundaries": a IA integrada entra como segunda
  exceção, com as mesmas salvaguardas (desligada por padrão, por conta e por
  chat, só leitura e rascunho, só sob pedido).
- `PRODUCT.md`, a página de privacidade e a de acesso à rede no site.
- Guia `docs/_guide/ai-assistants.md` ganha a seção da IA integrada.

## 7. Testes

- Montagem e leitura de cada provedor contra um servidor HTTP local de teste
  (127.0.0.1, porta aleatória), conferindo método, caminho, cabeçalhos e
  corpo, com respostas de sucesso, recusa e erro. Sem chave nem conta real.
- Transcrição: limite, nomes que são números, "Você", menções, mídia, ordem.
- Perguntas pendentes: JSON válido, número inexistente, JSON ruim.
- Liberação: conta desligada, chat não liberado abre consentimento, chat
  bloqueado recusa, app travado descarta.
- Geração: resposta velha descartada ao fechar, ao trocar de conta e ao
  começar outro pedido.
- Sugestão: entra marcada como do assistente; substituir entra no desfazer.
- Segredos: `keyring_core::mock::Store`.
- Demo: a seção de Configurações e o diálogo com um resultado de amostra.

## 8. Critério de pronto

Todas as checagens do `AGENTS.md` passam; os testes da seção 7 existem e
passam; a documentação da seção 6 está atualizada; nenhum texto de mensagem
ou chave aparece em log.
