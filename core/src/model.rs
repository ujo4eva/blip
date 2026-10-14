#[derive(Debug)]
pub struct Contact {
    pub id: u64,
    pub name: String,
}

#[derive(Debug)]
pub struct Chat {
    pub id: u64,
    pub name: String,
    pub kind: ChatKind,
}

#[derive(Debug)]
pub enum ChatKind {
    OneToOne,
    Group,
}

#[derive(Debug)]
pub struct Message {
    pub id: u64,
    pub chat_id: u64,
    pub sender: Option<String>,
    pub body: String,
    pub outgoing: bool,
    pub sent_at: u64,
}
