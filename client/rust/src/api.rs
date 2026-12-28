use crate::frb_generated::StreamSink;

pub fn listen(events: StreamSink<String>) {
    crate::host::listen(events);
}

pub async fn command(request: String) -> Result<String, String> {
    crate::host::dispatch(request).await
}
